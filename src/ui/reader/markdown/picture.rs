//! Source selection for the reader's HTML image subset.
use super::html::{Element, is_html_whitespace};
use crate::ui::reader::images::ImageHints;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct ImageEnvironment {
    pub dark: bool,
    pub viewport: f32,
    pub scale: f32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PictureSource {
    pub fallback: String,
    alternatives: Vec<Source>,
}

impl From<String> for PictureSource {
    fn from(fallback: String) -> Self {
        Self {
            fallback,
            alternatives: Vec::new(),
        }
    }
}

impl PictureSource {
    pub(super) fn from_html(img: &Element, mut alternatives: Vec<Source>) -> Self {
        let fallback = img.attr("src").unwrap_or_default().trim().to_string();
        if let Some(mut source) = Source::parse(img) {
            // The img's src is its implicit 1x candidate for a density set.
            if !fallback.is_empty()
                && !source.widths
                && !source
                    .candidates
                    .iter()
                    .any(|candidate| candidate.value == 1.0)
            {
                let index = source
                    .candidates
                    .partition_point(|candidate| candidate.value < 1.0);
                source.candidates.insert(
                    index,
                    Candidate {
                        url: fallback.clone(),
                        value: 1.0,
                    },
                );
            }
            alternatives.push(source);
        }
        Self {
            fallback,
            alternatives,
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.fallback.is_empty() && self.alternatives.is_empty()
    }

    pub(super) fn select(&self, env: ImageEnvironment, hints: ImageHints) -> (&str, ImageHints) {
        for source in &self.alternatives {
            if !media_matches(&source.media, env) {
                continue;
            }
            let mut hints = ImageHints {
                width: source.hints.width.or(hints.width),
                height: source.hints.height.or(hints.height),
                ..hints
            };
            let slot = if source.widths {
                env.viewport
                    .min(hints.width.map_or(env.viewport, |width| width as f32))
                    .max(1.0)
            } else {
                1.0
            };
            let threshold = slot * env.scale;
            let index = source
                .candidates
                .partition_point(|candidate| candidate.value < threshold);
            let best = &source.candidates[index.min(source.candidates.len() - 1)];
            let density = best.value / slot;
            hints.density = (density > 1.0).then_some(density);
            return (&best.url, hints);
        }
        (&self.fallback, hints)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Source {
    media: String,
    candidates: Vec<Candidate>,
    widths: bool,
    hints: ImageHints,
}

impl Source {
    pub(super) fn parse(element: &Element) -> Option<Self> {
        let source = element.name == "source";
        if source
            && element.attr("type").is_some_and(|mime| {
                !matches!(
                    mime.trim().to_ascii_lowercase().as_str(),
                    "" | "image/svg+xml" | "image/png" | "image/jpeg" | "image/gif" | "image/webp"
                )
            })
        {
            return None;
        }
        let mut text = element.attr("srcset")?;
        let mut candidates = Vec::new();
        let mut widths = None;
        while !text.is_empty() {
            text = text.trim_start_matches(|ch| ch == ',' || is_html_whitespace(ch));
            let end = text.find(is_html_whitespace).unwrap_or(text.len());
            let token = &text[..end];
            text = &text[end..];
            let (url, descriptor) = if token.ends_with(',') {
                (token.trim_end_matches(','), "")
            } else {
                let (descriptor, rest) = text.split_once(',').unwrap_or((text, ""));
                text = rest;
                (token, descriptor.trim_matches(is_html_whitespace))
            };
            let (width, value) = if descriptor.is_empty() {
                (false, Some(1.0))
            } else if let Some(value) = descriptor.strip_suffix('w') {
                (true, value.parse::<u32>().ok().map(|v| v as f32))
            } else {
                (
                    false,
                    descriptor
                        .strip_suffix('x')
                        .and_then(|v| v.parse::<f32>().ok()),
                )
            };
            if let Some(value) = value.filter(|v| v.is_finite() && *v > 0.0)
                && !url.is_empty()
            {
                if widths.is_some_and(|old| old != width) {
                    return None;
                }
                widths = Some(width);
                candidates.push(Candidate {
                    url: url.to_string(),
                    value,
                });
            }
        }
        candidates.sort_by(|a, b| a.value.total_cmp(&b.value));
        Some(Self {
            media: if source {
                element
                    .attr("media")
                    .unwrap_or_default()
                    .to_ascii_lowercase()
            } else {
                String::new()
            },
            candidates,
            widths: widths?,
            hints: if source {
                image_hints(element)
            } else {
                ImageHints::default()
            },
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Candidate {
    url: String,
    value: f32,
}

fn media_matches(media: &str, env: ImageEnvironment) -> bool {
    media.trim().is_empty()
        || media.split(',').any(|query| {
            let mut rest = query.trim();
            if matches!(rest, "all" | "screen") {
                return true;
            }
            loop {
                let Some((condition, tail)) =
                    rest.strip_prefix('(').and_then(|s| s.split_once(')'))
                else {
                    return false;
                };
                let Some((feature, value)) = condition.split_once(':') else {
                    return false;
                };
                let value = value.trim();
                let width = value
                    .strip_suffix("px")
                    .and_then(|v| v.parse::<f32>().ok())
                    .filter(|v| v.is_finite() && *v >= 0.0);
                let matches = match feature.trim() {
                    "prefers-color-scheme" => value == if env.dark { "dark" } else { "light" },
                    "min-width" => width.is_some_and(|w| env.viewport >= w),
                    "max-width" => width.is_some_and(|w| env.viewport <= w),
                    "width" => width == Some(env.viewport),
                    _ => false,
                };
                if !matches {
                    return false;
                }
                if tail.trim().is_empty() {
                    return true;
                }
                let Some(tail) = tail.trim_start().strip_prefix("and") else {
                    return false;
                };
                rest = tail.trim_start();
            }
        })
}

pub(super) fn image_hints(element: &Element) -> ImageHints {
    let parse = |name: &str| {
        element
            .attr(name)
            .and_then(|value| value.trim().parse::<u32>().ok())
            .filter(|value| *value > 0)
    };
    ImageHints {
        width: parse("width"),
        height: parse("height"),
        ..ImageHints::default()
    }
}
