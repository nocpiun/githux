//! Tests for `<details>`/`<summary>` disclosures: AST parsing, DocText
//! visibility, security/malformed handling, virtual & Flow layout heights,
//! nested/sibling independence, keyboard toggle, selection, and document reset.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{Modifiers, TestAppContext, VisualTestContext, px};

use super::ast::{Block, Style, parse};
use super::doctext::DocText;
use crate::content::PreparedBody;
use crate::ui::reader::tests::open;
use crate::ui::reader::{DocumentKind, LinkTarget, MarkdownLayout, ReaderAction};

/// Real-shaped Codex Review Summary comment matching public
/// `nocpiun/githux` issue comment 7270665442.
pub(crate) const CODEX_REVIEW_SUMMARY: &str = r#"<!-- codex-pull-request-review-summary -->
<!-- codex-review-state:v1 {"code_review":{"commit_sha":"6230b7ebdd5080731396309dcf254b006b8e7b0d","has_any_findings":false,"has_unresolved_findings":false,"status":"completed"},"security_review":{"commit_sha":"ff34eb9143167e71e2bab2404c42b87c1431acf6","has_any_findings":null,"has_unresolved_findings":null,"status":"completed"}} -->
<!-- codex-security-review:v1 {"blockingSeverityThreshold":"P0","headSha":"ff34eb9143167e71e2bab2404c42b87c1431acf6","mergeGateEnabled":false,"pullRequestNumber":144,"repository":"nocpiun/githux","status":"completed"} -->
<details>
<summary><strong>Codex Review Summary</strong>: ✅ Completed</summary>

This comment shows the latest Codex review activity on this pull request.

| Review | Status | Commit | Review trigger |
| --- | --- | --- | --- |
| 📝 **Code Review** | ✅ **Completed** <relative-time datetime="2026-11-30T06:51:48.766588Z">2026-11-30T06:51:48.766588Z</relative-time> | `6230b7e` | Manual request |
| 🔒 **Security Review** | ✅ **Completed** <relative-time datetime="2026-11-30T06:29:23.112828Z">2026-11-30T06:29:23.112828Z</relative-time> | `ff34eb9` | PR opened |



<details> <summary>ℹ️ About Codex in GitHub</summary>
<br/>

[Your team has set up Codex to review pull requests in this repo](https://chatgpt.com/codex/cloud/settings/general). Reviews are triggered when you
- Open a pull request for review
- Mark a draft as ready
- Comment "@codex review" or "@codex security review".

Codex reacts with 👀 while any review is running, comments if it has suggestions, and reacts with 👍 once all reviews finish with no findings.

</details>

</details>
"#;

fn frames(cx: &mut VisualTestContext) {
    for _ in 0..4 {
        cx.run_until_parked();
        cx.update(|w, cx| w.simulate_next_frame(cx));
    }
}

#[test]
fn codex_review_summary_ast_and_doctext_match_real_shape() {
    for source in [
        CODEX_REVIEW_SUMMARY.to_string(),
        // Also verify adjacent closing tags with no blank line between them.
        CODEX_REVIEW_SUMMARY.replace("</details>\n\n</details>", "</details>\n</details>"),
    ] {
        let doc = parse(&source);
        assert_eq!(doc.blocks.len(), 1, "{:#?}", doc.blocks);
        let Block::Details {
            id,
            summary,
            default_open,
            body,
        } = &doc.blocks[0]
        else {
            panic!(
                "expected top-level Block::Details, got {:#?}",
                doc.blocks[0]
            );
        };
        assert_eq!(*id, 0);
        assert!(!default_open, "closed by default without open attribute");
        assert_eq!(summary.text, "Codex Review Summary: ✅ Completed");
        assert_eq!(
            summary.styles,
            vec![(0.."Codex Review Summary".len(), Style::Strong)],
            "only the <strong> run is bold; trailing status stays regular"
        );
        // Body: intro paragraph, GFM table, nested About Codex disclosure.
        assert_eq!(body.len(), 3, "{body:#?}");
        assert!(matches!(&body[0], Block::Paragraph(p) if p.text.contains("latest Codex review")));
        let Block::Table { head, rows, .. } = &body[1] else {
            panic!(
                "expected GFM table inside outer disclosure, got {:#?}",
                body[1]
            );
        };
        assert_eq!(head.len(), 4);
        assert_eq!(rows.len(), 2);
        assert!(rows[0][1].text.contains("2026-11-30T06:51:48.766588Z"));

        let Block::Details {
            id: inner_id,
            summary: inner_summary,
            default_open: inner_open,
            body: inner_body,
        } = &body[2]
        else {
            panic!("expected nested Block::Details, got {:#?}", body[2]);
        };
        assert_eq!(*inner_id, 1);
        assert!(!inner_open);
        assert_eq!(inner_summary.text, "ℹ️ About Codex in GitHub");
        assert!(inner_summary.styles.is_empty());
        assert_eq!(inner_body.len(), 3, "{inner_body:#?}");
        assert!(matches!(&inner_body[0], Block::Paragraph(p) if !p.links.is_empty()));
        assert!(matches!(&inner_body[1], Block::List { items, .. } if items.len() == 3));
        assert!(
            matches!(&inner_body[2], Block::Paragraph(p) if p.text.contains('👀') && p.text.contains('👍'))
        );

        // DocText reflects visibility in each disclosure state.
        let closed = DocText::build(&doc.blocks);
        assert!(closed.text().contains("Codex Review Summary: ✅ Completed"));
        assert!(!closed.text().contains("latest Codex review"));
        assert!(!closed.text().contains("About Codex in GitHub"));

        let outer_only = DocText::build_with_disclosures(&doc.blocks, Some(&[true, false]));
        assert!(outer_only.text().contains("latest Codex review"));
        assert!(
            outer_only
                .text()
                .contains("Review\tStatus\tCommit\tReview trigger")
        );
        assert!(outer_only.text().contains("ℹ️ About Codex in GitHub"));
        assert!(!outer_only.text().contains("Your team has set up Codex"));

        let both_open = DocText::build_with_disclosures(&doc.blocks, Some(&[true, true]));
        assert!(both_open.text().contains("Your team has set up Codex"));
        let link_at = both_open.text().find("Your team").unwrap();
        assert_eq!(
            both_open.link_at(link_at).as_deref(),
            Some("https://chatgpt.com/codex/cloud/settings/general")
        );
    }
}

#[test]
fn default_open_siblings_and_malformed_fragments_degrade_safely() {
    // Boolean `open` attribute variants.
    for attr in ["open", "open=\"\"", "open=\"open\"", "open=\"false\""] {
        let doc = parse(&format!(
            "<details {attr}><summary>S</summary><p>B</p></details>"
        ));
        let Block::Details { default_open, .. } = &doc.blocks[0] else {
            panic!("expected Details for {attr}: {:?}", doc.blocks);
        };
        assert!(
            *default_open,
            "presence of `open` ({attr}) opens by default"
        );
    }

    // Missing summary falls back to "Details".
    let doc = parse("<details><p>Hidden body</p></details>");
    let Block::Details { summary, body, .. } = &doc.blocks[0] else {
        panic!("expected Details: {:?}", doc.blocks);
    };
    assert_eq!(summary.text, "Details");
    assert_eq!(body.len(), 1);

    // Sibling disclosures get independent IDs.
    let doc = parse(
        "<details><summary>First</summary>\n\nBody 1\n\n</details>\n\n<details open><summary>Second</summary>\n\nBody 2\n\n</details>",
    );
    assert_eq!(doc.blocks.len(), 2);
    assert!(matches!(
        &doc.blocks[0],
        Block::Details {
            id: 0,
            default_open: false,
            ..
        }
    ));
    assert!(matches!(
        &doc.blocks[1],
        Block::Details {
            id: 1,
            default_open: true,
            ..
        }
    ));

    // Unclosed `<details>` at EOF auto-closes gracefully.
    let doc = parse("<details>\n<summary>Unclosed</summary>\n\nStill visible when opened");
    assert_eq!(doc.blocks.len(), 1);
    assert!(matches!(&doc.blocks[0], Block::Details { id: 0, body, .. } if body.len() == 1));

    // Unclosed `<details>` inside a blockquote does not swallow following blocks.
    let doc = parse("> <details>\n> <summary>Quoted</summary>\n>\n> Inside quote\n\nOutside quote");
    assert_eq!(doc.blocks.len(), 2, "{:#?}", doc.blocks);
    assert!(
        matches!(&doc.blocks[0], Block::Quote { body, .. } if matches!(&body[0], Block::Details { .. }))
    );
    assert!(matches!(&doc.blocks[1], Block::Paragraph(p) if p.text == "Outside quote"));

    // Stray `</details>` and stray `<summary>` degrade gracefully.
    let doc = parse("</details>\n\n<summary>Orphan summary</summary>\n\nAfter");
    let text = DocText::build(&doc.blocks).text().to_string();
    assert!(text.contains("Orphan summary"), "{text:?}");
    assert!(text.contains("After"), "{text:?}");

    // Deep nesting past MAX_DETAILS_DEPTH flattens without overflowing.
    let deep = format!(
        "{}<p>leaf</p>{}",
        "<details><summary>d</summary>".repeat(64),
        "</details>".repeat(64)
    );
    let doc = parse(&deep);
    assert!(!doc.blocks.is_empty());

    // Active HTML is never executed or allowed to open a disclosure.
    let evil = parse("<script><details><summary>Evil</summary>alert(1)</details></script>");
    assert!(evil.blocks.is_empty(), "{:#?}", evil.blocks);

    let sanitized = parse(
        "<details onclick=\"alert(1)\"><summary onmouseover=\"x()\">Safe</summary><script>bad()</script><p>Good</p></details>",
    );
    let Block::Details { summary, .. } = &sanitized.blocks[0] else {
        panic!("expected Details: {:?}", sanitized.blocks);
    };
    assert_eq!(summary.text, "Safe");
    let full = DocText::build_with_disclosures(&sanitized.blocks, Some(&[true]))
        .text()
        .to_string();
    assert!(full.contains("Good"), "{full:?}");
    assert!(!full.contains("alert"), "{full:?}");
    assert!(!full.contains("bad()"), "{full:?}");
}

#[gpui::test]
fn codex_review_summary_click_toggle_nested_and_heights_in_virtual_and_flow(
    cx: &mut TestAppContext,
) {
    for layout in [MarkdownLayout::Default, MarkdownLayout::FlushFlow] {
        let (reader, cx) = open(
            cx,
            PreparedBody::Utf8 {
                text: CODEX_REVIEW_SUMMARY.to_string(),
                has_bom: false,
            },
            DocumentKind::Markdown,
        );
        let layout_changes = Rc::new(Cell::new(0usize));
        let layout_changes_cb = layout_changes.clone();
        let clicked_links = Rc::new(std::cell::RefCell::new(Vec::<String>::new()));
        let clicked_links_cb = clicked_links.clone();
        reader.update(cx, |r, cx| {
            r.set_markdown_layout(layout, cx);
            r.on_layout_changed(Rc::new(move |_, _| {
                layout_changes_cb.set(layout_changes_cb.get() + 1);
            }));
            r.on_action(Rc::new(move |ReaderAction::Link(target), _, _| {
                if let LinkTarget::External { url } = target {
                    clicked_links_cb.borrow_mut().push(url);
                }
            }));
        });
        cx.simulate_resize(gpui::size(px(860.), px(640.)));
        frames(cx);

        let document = reader.read_with(cx, |r, _| r.markdown().unwrap().clone());
        // Initially closed: only outer summary is painted and in DocText.
        assert_eq!(
            document.read_with(cx, |d, _| d.disclosure_states().to_vec()),
            vec![false, false],
            "{layout:?}"
        );
        let outer_summary = cx
            .debug_bounds("markdown-disclosure-summary-0")
            .expect("outer summary must be painted");
        assert!(
            cx.debug_bounds("markdown-disclosure-body-0").is_none(),
            "outer body must be hidden initially ({layout:?})"
        );
        assert!(
            cx.debug_bounds("markdown-disclosure-summary-1").is_none(),
            "nested summary must be hidden while outer is closed ({layout:?})"
        );
        let collapsed_bounds = cx
            .debug_bounds("markdown-disclosure-0")
            .expect("outer disclosure painted");
        let collapsed_text = document.read_with(cx, |d, _| d.document_text().to_string());
        assert!(collapsed_text.contains("Codex Review Summary: ✅ Completed"));
        assert!(!collapsed_text.contains("Manual request"));

        // Click outer summary -> reveals table and nested summary (still closed).
        let changes_before_open = layout_changes.get();
        cx.simulate_click(outer_summary.center(), Modifiers::none());
        frames(cx);

        assert_eq!(
            document.read_with(cx, |d, _| d.disclosure_states().to_vec()),
            vec![true, false],
            "{layout:?}"
        );
        let outer_open_bounds = cx
            .debug_bounds("markdown-disclosure-0")
            .expect("outer disclosure painted after open");
        assert!(
            outer_open_bounds.size.height > collapsed_bounds.size.height + px(40.0),
            "opening outer disclosure must grow height ({layout:?}): {collapsed_bounds:?} -> {outer_open_bounds:?}"
        );
        if layout.is_flow() {
            assert!(
                layout_changes.get() > changes_before_open,
                "Flow host must receive on_layout_changed when disclosure expands"
            );
        }
        assert!(
            cx.debug_bounds("markdown-disclosure-body-0").is_some(),
            "outer body must be painted ({layout:?})"
        );
        let inner_summary = cx
            .debug_bounds("markdown-disclosure-summary-1")
            .expect("nested About Codex summary must be painted once outer opens");
        assert!(
            cx.debug_bounds("markdown-disclosure-body-1").is_none(),
            "nested About Codex body must stay closed independently ({layout:?})"
        );

        // Click nested summary -> reveals About Codex body without closing outer.
        cx.simulate_click(inner_summary.center(), Modifiers::none());
        frames(cx);

        assert_eq!(
            document.read_with(cx, |d, _| d.disclosure_states().to_vec()),
            vec![true, true],
            "{layout:?}"
        );
        assert!(
            cx.debug_bounds("markdown-disclosure-body-1").is_some(),
            "nested body must be painted after click ({layout:?})"
        );
        let both_open_bounds = cx
            .debug_bounds("markdown-disclosure-0")
            .expect("outer disclosure painted with nested open");
        assert!(
            both_open_bounds.size.height > outer_open_bounds.size.height + px(40.0),
            "opening nested disclosure must grow height further ({layout:?}): {outer_open_bounds:?} -> {both_open_bounds:?}"
        );
        let open_text = document.read_with(cx, |d, _| d.document_text().to_string());
        assert!(open_text.contains("Manual request"));
        assert!(open_text.contains("Your team has set up Codex"));

        // Click outer summary again -> collapses outer, preserves inner's state.
        let outer_summary = cx
            .debug_bounds("markdown-disclosure-summary-0")
            .expect("outer summary still painted");
        cx.simulate_click(outer_summary.center(), Modifiers::none());
        frames(cx);

        assert_eq!(
            document.read_with(cx, |d, _| d.disclosure_states().to_vec()),
            vec![false, true],
            "closing outer keeps nested state independent ({layout:?})"
        );
        assert!(cx.debug_bounds("markdown-disclosure-body-0").is_none());
        assert!(cx.debug_bounds("markdown-disclosure-body-1").is_none());
        let recollapsed_bounds = cx
            .debug_bounds("markdown-disclosure-0")
            .expect("outer disclosure painted after collapse");
        assert!(
            (f32::from(recollapsed_bounds.size.height) - f32::from(collapsed_bounds.size.height))
                .abs()
                < 2.0,
            "collapsing must restore original height ({layout:?}): {collapsed_bounds:?} vs {recollapsed_bounds:?}"
        );

        // Re-opening outer shows nested already open.
        cx.simulate_click(outer_summary.center(), Modifiers::none());
        frames(cx);
        assert!(cx.debug_bounds("markdown-disclosure-body-1").is_some());
        assert!(clicked_links.borrow().is_empty());
    }
}

#[gpui::test]
fn link_inside_summary_navigates_without_toggling_disclosure(cx: &mut TestAppContext) {
    let source = "<details>\n<summary><a href=\"https://example.com/docs\">Docs Link</a> suffix</summary>\n\nBody text.\n\n</details>\n";
    let (reader, cx) = open(
        cx,
        PreparedBody::Utf8 {
            text: source.to_string(),
            has_bom: false,
        },
        DocumentKind::Markdown,
    );
    let clicked = Rc::new(std::cell::RefCell::new(Vec::<String>::new()));
    let clicked_cb = clicked.clone();
    reader.update(cx, |r, _| {
        r.on_action(Rc::new(move |ReaderAction::Link(target), _, _| {
            if let LinkTarget::External { url } = target {
                clicked_cb.borrow_mut().push(url);
            }
        }));
    });
    cx.simulate_resize(gpui::size(px(800.), px(400.)));
    frames(cx);

    let document = reader.read_with(cx, |r, _| r.markdown().unwrap().clone());
    let summary = cx
        .debug_bounds("markdown-disclosure-summary-0")
        .expect("summary painted");
    // Click near the start of "Docs Link" (past the triangle marker).
    let link_point = gpui::point(summary.origin.x + px(30.0), summary.center().y);
    cx.simulate_click(link_point, Modifiers::none());
    frames(cx);

    assert_eq!(
        clicked.borrow().as_slice(),
        &["https://example.com/docs".to_string()],
        "clicking link inside summary must emit ReaderAction::Link"
    );
    assert_eq!(
        document.read_with(cx, |d, _| d.disclosure_states().to_vec()),
        vec![false],
        "clicking link inside summary must not toggle the disclosure"
    );
}

#[test]
fn summary_images_stay_in_summary_in_single_block_and_cross_fragment_forms() {
    for (label, source, expected_text) in [
        (
            "single-block image-only",
            "<details><summary><img src=\"badge.png\" alt=\"Status\"></summary><p>Body</p></details>",
            "Status",
        ),
        (
            "single-block empty-alt image-only",
            "<details><summary><img src=\"badge.png\" alt=\"\"></summary><p>Body</p></details>",
            "",
        ),
        (
            "cross-fragment image + text",
            "<details>\n<summary><img src=\"badge.png\" alt=\"Status\"> Build</summary>\n\nBody\n\n</details>",
            "Status Build",
        ),
    ] {
        let doc = parse(source);
        assert_eq!(doc.blocks.len(), 1, "{label}: {:#?}", doc.blocks);
        let Block::Details {
            summary,
            default_open,
            body,
            ..
        } = &doc.blocks[0]
        else {
            panic!("{label}: expected Block::Details");
        };
        assert!(!default_open, "{label}");
        assert_eq!(summary.text, expected_text, "{label}");
        assert_eq!(summary.cell_images.len(), 1, "{label}: {summary:?}");
        assert_eq!(summary.cell_images[0].url.fallback, "badge.png", "{label}");
        assert!(
            !body.iter().any(|b| matches!(b, Block::Image { .. })),
            "{label}: summary image must not be moved into collapsible body: {body:#?}"
        );
        // Collapsed DocText still registers the summary pieces and excludes body.
        let model = DocText::build(&doc.blocks);
        assert!(
            !model.text().contains("Body"),
            "{label}: {:?}",
            model.text()
        );
        assert_eq!(
            model.units_of(0).count(),
            super::ast::cell_parts(summary).len(),
            "{label}: DocText units must match cell_parts"
        );
    }
}

#[gpui::test]
fn small_pointer_jitter_within_threshold_still_toggles_disclosure(cx: &mut TestAppContext) {
    for layout in [MarkdownLayout::Default, MarkdownLayout::FlushFlow] {
        let (reader, cx) = open(
            cx,
            PreparedBody::Utf8 {
                text:
                    "<details>\n<summary>Jitter Target</summary>\n\nRevealed body.\n\n</details>\n"
                        .to_string(),
                has_bom: false,
            },
            DocumentKind::Markdown,
        );
        reader.update(cx, |r, cx| r.set_markdown_layout(layout, cx));
        cx.simulate_resize(gpui::size(px(800.), px(400.)));
        frames(cx);

        let document = reader.read_with(cx, |r, _| r.markdown().unwrap().clone());
        let summary = cx
            .debug_bounds("markdown-disclosure-summary-0")
            .expect("summary painted");
        let down = summary.center();
        let jitter = gpui::point(down.x + px(2.0), down.y + px(1.0));
        cx.simulate_mouse_down(down, gpui::MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_move(jitter, Some(gpui::MouseButton::Left), Modifiers::none());
        cx.simulate_mouse_up(jitter, gpui::MouseButton::Left, Modifiers::none());
        frames(cx);

        assert_eq!(
            document.read_with(cx, |d, _| d.disclosure_states().to_vec()),
            vec![true],
            "minor pointer jitter under 4px must still toggle disclosure ({layout:?})"
        );
    }
}

#[gpui::test]
fn math_inside_disclosure_keeps_following_paragraph_units_and_links_aligned(
    cx: &mut TestAppContext,
) {
    let source = "<details open>\n<summary>Formula</summary>\n\n$$\nx^2 + y^2 = z^2\n$$\n\n[Open Guide](https://example.com/guide)\n\n</details>\n";
    let (reader, cx) = open(
        cx,
        PreparedBody::Utf8 {
            text: source.to_string(),
            has_bom: false,
        },
        DocumentKind::Markdown,
    );
    let clicked = Rc::new(std::cell::RefCell::new(Vec::<String>::new()));
    let clicked_cb = clicked.clone();
    reader.update(cx, |r, _| {
        r.on_action(Rc::new(move |ReaderAction::Link(target), _, _| {
            if let LinkTarget::External { url } = target {
                clicked_cb.borrow_mut().push(url);
            }
        }));
    });
    cx.simulate_resize(gpui::size(px(800.), px(400.)));
    frames(cx);

    let body = cx
        .debug_bounds("markdown-disclosure-body-0")
        .expect("open disclosure body painted");
    // The link paragraph sits at the bottom of the disclosure body (below the math block).
    let link_point = gpui::point(body.origin.x + px(24.0), body.bottom() - px(8.0));
    cx.simulate_click(link_point, Modifiers::none());
    frames(cx);

    assert_eq!(
        clicked.borrow().as_slice(),
        &["https://example.com/guide".to_string()],
        "display math in a disclosure must not shift the following paragraph's link unit"
    );
}

#[gpui::test]
fn keyboard_toggle_default_open_selection_rerender_and_document_isolation(cx: &mut TestAppContext) {
    let source = r#"<details open>
<summary>Initially Open</summary>

Open body paragraph.

</details>

<details>
<summary>Keyboard Target</summary>

Hidden until keyboard toggle.

</details>
"#;
    let (reader, cx) = open(
        cx,
        PreparedBody::Utf8 {
            text: source.to_string(),
            has_bom: false,
        },
        DocumentKind::Markdown,
    );
    cx.simulate_resize(gpui::size(px(800.), px(500.)));
    frames(cx);

    let document = reader.read_with(cx, |r, _| r.markdown().unwrap().clone());
    assert_eq!(
        document.read_with(cx, |d, _| d.disclosure_states().to_vec()),
        vec![true, false]
    );
    assert!(cx.debug_bounds("markdown-disclosure-body-0").is_some());
    assert!(cx.debug_bounds("markdown-disclosure-body-1").is_none());

    // Keyboard toggle via Enter and Space on the second disclosure's focus handle.
    let focus_1 = document
        .read_with(cx, |d, _| d.disclosure_focus(1))
        .expect("second disclosure has a focus handle");
    cx.update(|window, cx| window.focus(&focus_1, cx));
    frames(cx);

    cx.simulate_keystrokes("enter");
    frames(cx);
    assert_eq!(
        document.read_with(cx, |d, _| d.disclosure_states().to_vec()),
        vec![true, true]
    );
    assert!(cx.debug_bounds("markdown-disclosure-body-1").is_some());

    cx.simulate_keystrokes("space");
    frames(cx);
    assert_eq!(
        document.read_with(cx, |d, _| d.disclosure_states().to_vec()),
        vec![true, false]
    );
    assert!(cx.debug_bounds("markdown-disclosure-body-1").is_none());

    // Normal rerender (notify / resize) preserves disclosure states.
    document.update(cx, |_, cx| cx.notify());
    cx.simulate_resize(gpui::size(px(760.), px(500.)));
    frames(cx);
    assert_eq!(
        document.read_with(cx, |d, _| d.disclosure_states().to_vec()),
        vec![true, false]
    );

    // Dragging across a summary selects text without toggling the disclosure.
    let summary_0 = cx
        .debug_bounds("markdown-disclosure-summary-0")
        .expect("first summary painted");
    let start = gpui::point(summary_0.origin.x + px(24.0), summary_0.center().y);
    let end = gpui::point(summary_0.origin.x + px(110.0), summary_0.center().y);
    cx.simulate_mouse_down(start, gpui::MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(end, Some(gpui::MouseButton::Left), Modifiers::none());
    cx.simulate_mouse_move(end, Some(gpui::MouseButton::Left), Modifiers::none());
    cx.simulate_mouse_up(end, gpui::MouseButton::Left, Modifiers::none());
    frames(cx);
    assert_eq!(
        document.read_with(cx, |d, _| d.disclosure_states().to_vec()),
        vec![true, false],
        "drag selection across summary must not toggle disclosure"
    );
    let selected = document.read_with(cx, |d, _| d.selected_text());
    assert!(
        !selected.is_empty() && "Initially Open".contains(selected.trim()),
        "drag across summary must select summary text: {selected:?}"
    );

    // Replacing document via `reset` and `ReaderView::show` must not bleed state.
    let closed_pair = "<details><summary>A</summary>\n\nBody A\n\n</details>\n\n<details><summary>B</summary>\n\nBody B\n\n</details>";
    document.update(cx, |d, cx| d.reset(closed_pair, cx));
    frames(cx);
    assert_eq!(
        document.read_with(cx, |d, _| d.disclosure_states().to_vec()),
        vec![false, false],
        "reset must not inherit open state from previous document"
    );

    cx.update(|window, cx| {
        reader.update(cx, |r, cx| {
            r.show(
                PreparedBody::Utf8 {
                    text: closed_pair.to_string(),
                    has_bom: false,
                },
                DocumentKind::Markdown,
                window,
                cx,
            );
        });
    });
    frames(cx);
    let fresh_doc = reader.read_with(cx, |r, _| r.markdown().unwrap().clone());
    assert_eq!(
        fresh_doc.read_with(cx, |d, _| d.disclosure_states().to_vec()),
        vec![false, false],
        "ReaderView::show must start fresh with no disclosure state bleed"
    );
}

#[gpui::test]
fn a_mention_inside_a_disclosure_opens_after_expanding(cx: &mut TestAppContext) {
    let source = "<details><summary>Reviewers</summary>\n\nRequested from @james-elicx on review.\n\n</details>";
    let (reader, cx) = open(
        cx,
        PreparedBody::Utf8 {
            text: source.to_string(),
            has_bom: false,
        },
        DocumentKind::Markdown,
    );
    cx.simulate_resize(gpui::size(px(860.), px(640.)));
    frames(cx);

    // A collapsed body is not laid out, so its mention has no hitbox at all.
    assert!(
        reader.read_with(cx, |r, cx| r.link_boxes(cx)).is_empty(),
        "the hidden mention must not be clickable while collapsed"
    );

    let summary = cx
        .debug_bounds("markdown-disclosure-summary-0")
        .expect("the summary is painted");
    cx.simulate_click(summary.center(), Modifiers::none());
    frames(cx);
    assert_eq!(
        reader.read_with(cx, |r, cx| {
            r.markdown().unwrap().read(cx).disclosure_states().to_vec()
        }),
        vec![true]
    );

    let boxes = reader.read_with(cx, |r, cx| r.link_boxes(cx));
    assert_eq!(boxes.len(), 1, "the revealed mention paints one rectangle");
    cx.simulate_click(boxes[0].center(), Modifiers::none());
    cx.run_until_parked();
    assert_eq!(
        reader.read_with(cx, |r, _| r.last_action().cloned()),
        Some(ReaderAction::Link(LinkTarget::User {
            login: "james-elicx".into()
        }))
    );
}

/// A border quad painted in the theme's keyboard-focus colour. Pointer
/// activation must paint none; keyboard focus must paint exactly one that hugs
/// the summary content instead of spanning the reading column.
fn focus_ring_quads(cx: &mut VisualTestContext) -> Vec<gpui::Quad> {
    let focus = cx.update(|_, cx| {
        use ely_core::theme::ActiveTheme as _;
        cx.theme().colors.focus
    });
    cx.update(|window, _| {
        let mut rings: Vec<gpui::Quad> = Vec::new();
        for quad in window.painted_quads() {
            let visible = quad.bounds.intersect(&quad.content_mask.bounds);
            let bordered = quad.border_widths.top.0 > 0.0
                || quad.border_widths.right.0 > 0.0
                || quad.border_widths.bottom.0 > 0.0
                || quad.border_widths.left.0 > 0.0;
            // GPUI paints one quad per border edge; collapse them back into
            // the single ring they describe.
            let known = rings
                .iter()
                .any(|ring: &gpui::Quad| ring.bounds == quad.bounds);
            if bordered
                && visible.size.width.0 > 0.0
                && visible.size.height.0 > 0.0
                && quad.border_color == focus
                && !known
            {
                rings.push(quad);
            }
        }
        rings
    })
}

const NESTED_DISCLOSURES: &str = "<details>\n<summary>Outer summary target</summary>\n\nOuter body text.\n\n<details>\n<summary>In</summary>\n\nInner body text.\n\n</details>\n\n</details>\n";

fn open_nested(
    cx: &mut TestAppContext,
) -> (
    gpui::Entity<super::document::MarkdownView>,
    &mut VisualTestContext,
) {
    let (reader, cx) = open(
        cx,
        PreparedBody::Utf8 {
            text: NESTED_DISCLOSURES.to_string(),
            has_bom: false,
        },
        DocumentKind::Markdown,
    );
    cx.simulate_resize(gpui::size(px(900.), px(500.)));
    frames(cx);
    let document = reader.read_with(cx, |r, _| r.markdown().unwrap().clone());
    (document, cx)
}

#[gpui::test]
fn pointer_activation_toggles_without_painting_a_focus_outline(cx: &mut TestAppContext) {
    let (document, cx) = open_nested(cx);
    assert!(
        focus_ring_quads(cx).is_empty(),
        "an untouched reader paints no focus ring"
    );

    let outer = cx
        .debug_bounds("markdown-disclosure-summary-0")
        .expect("outer summary painted");
    cx.simulate_click(outer.center(), Modifiers::none());
    frames(cx);
    assert_eq!(
        document.read_with(cx, |d, _| d.disclosure_states().to_vec()),
        vec![true, false],
        "a click opens the disclosure"
    );
    assert!(
        focus_ring_quads(cx).is_empty(),
        "pointer activation must not leave a focus outline across the reader"
    );

    cx.simulate_click(outer.center(), Modifiers::none());
    frames(cx);
    assert_eq!(
        document.read_with(cx, |d, _| d.disclosure_states().to_vec()),
        vec![false, false],
        "a second click closes the disclosure"
    );
    assert!(
        focus_ring_quads(cx).is_empty(),
        "closing by pointer keeps the outline absent"
    );

    // Reopen and toggle the nested disclosure from the pointer as well.
    let outer = cx
        .debug_bounds("markdown-disclosure-summary-0")
        .expect("outer summary painted");
    cx.simulate_click(outer.center(), Modifiers::none());
    frames(cx);
    let inner = cx
        .debug_bounds("markdown-disclosure-summary-1")
        .expect("nested summary painted once the outer is open");
    cx.simulate_click(inner.center(), Modifiers::none());
    frames(cx);
    assert_eq!(
        document.read_with(cx, |d, _| d.disclosure_states().to_vec()),
        vec![true, true],
        "nested disclosure toggles independently from the pointer"
    );
    assert!(
        focus_ring_quads(cx).is_empty(),
        "nested pointer activation paints no focus outline"
    );
}

#[gpui::test]
fn keyboard_focus_rings_only_the_summary_and_clears_when_focus_moves(cx: &mut TestAppContext) {
    use gpui::Focusable as _;

    let (document, cx) = open_nested(cx);
    let handle = document
        .read_with(cx, |d, _| d.disclosure_focus(0))
        .expect("outer disclosure focus handle");
    cx.update(|window, cx| window.focus(&handle, cx));
    frames(cx);
    assert!(
        focus_ring_quads(cx).is_empty(),
        "programmatic focus without keyboard input stays unpainted"
    );

    // Enter both focuses the summary in keyboard modality and toggles it.
    cx.simulate_keystrokes("enter");
    frames(cx);
    assert_eq!(
        document.read_with(cx, |d, _| d.disclosure_states().to_vec()),
        vec![true, false],
        "Enter opens the focused disclosure"
    );

    let scale = cx.update(|window, _| window.scale_factor());
    let row = cx
        .debug_bounds("markdown-disclosure-summary-0")
        .expect("outer summary painted")
        .scale(scale);
    let marker = cx
        .debug_bounds("markdown-disclosure-marker-0")
        .expect("outer marker painted")
        .scale(scale);
    let rings = focus_ring_quads(cx);
    assert_eq!(
        rings.len(),
        1,
        "keyboard focus paints exactly one localized ring: {rings:?}"
    );
    let ring = rings[0];
    assert!(
        ring.bounds.size.width.0 < row.size.width.0 - 40.0,
        "the focus ring hugs the summary content instead of the whole row: ring={:?}, row={:?}",
        ring.bounds,
        row
    );
    assert!(
        ring.bounds.left().0 <= marker.left().0 + 1.0 && ring.bounds.right().0 >= marker.right().0,
        "the ring encloses the disclosure marker: ring={:?}, marker={:?}",
        ring.bounds,
        marker
    );
    assert!(
        ring.bounds.size.height.0 >= marker.size.height.0,
        "the ring is tall enough for the summary line: ring={:?}",
        ring.bounds
    );
    assert_eq!(
        ring.corner_radii.top_left, ring.corner_radii.top_right,
        "the focus ring keeps one radius on every corner"
    );
    assert_eq!(
        ring.corner_radii.top_left, ring.corner_radii.bottom_left,
        "the focus ring keeps one radius on every corner"
    );

    cx.simulate_keystrokes("space");
    frames(cx);
    assert_eq!(
        document.read_with(cx, |d, _| d.disclosure_states().to_vec()),
        vec![false, false],
        "Space closes the focused disclosure"
    );
    assert_eq!(
        focus_ring_quads(cx).len(),
        1,
        "the ring stays while keyboard focus remains"
    );

    let document_focus = document.read_with(cx, |d, cx| d.focus_handle(cx));
    cx.update(|window, cx| window.focus(&document_focus, cx));
    frames(cx);
    assert!(
        focus_ring_quads(cx).is_empty(),
        "moving focus away removes the disclosure ring"
    );
}

#[gpui::test]
fn nested_disclosure_keyboard_focus_is_local_to_its_own_summary(cx: &mut TestAppContext) {
    let (document, cx) = open_nested(cx);
    let outer = cx
        .debug_bounds("markdown-disclosure-summary-0")
        .expect("outer summary painted");
    cx.simulate_click(outer.center(), Modifiers::none());
    frames(cx);
    let inner_handle = document
        .read_with(cx, |d, _| d.disclosure_focus(1))
        .expect("nested disclosure focus handle");
    cx.update(|window, cx| window.focus(&inner_handle, cx));
    cx.simulate_keystrokes("enter");
    frames(cx);
    assert_eq!(
        document.read_with(cx, |d, _| d.disclosure_states().to_vec()),
        vec![true, true],
        "the nested disclosure toggles while the outer stays open"
    );

    let scale = cx.update(|window, _| window.scale_factor());
    let inner_row = cx
        .debug_bounds("markdown-disclosure-summary-1")
        .expect("nested summary painted")
        .scale(scale);
    let rings = focus_ring_quads(cx);
    assert_eq!(rings.len(), 1, "one nested ring: {rings:?}");
    assert!(
        rings[0].bounds.size.width.0 < inner_row.size.width.0 - 40.0
            && rings[0].bounds.size.width.0 < 240.0,
        "the nested ring hugs its own short summary: ring={:?}, row={:?}",
        rings[0].bounds,
        inner_row
    );

    // A sibling-level focus change must not leave the nested ring behind.
    let outer_handle = document
        .read_with(cx, |d, _| d.disclosure_focus(0))
        .expect("outer disclosure focus handle");
    cx.update(|window, cx| window.focus(&outer_handle, cx));
    frames(cx);
    let rings = focus_ring_quads(cx);
    assert_eq!(rings.len(), 1, "only the focused disclosure rings");
    let outer_marker = cx
        .debug_bounds("markdown-disclosure-marker-0")
        .expect("outer marker")
        .scale(scale);
    assert!(
        rings[0].bounds.left().0 <= outer_marker.left().0 + 1.0,
        "the remaining ring belongs to the outer summary: ring={:?}, marker={:?}",
        rings[0].bounds,
        outer_marker
    );
}

#[gpui::test]
fn long_summary_wraps_inside_the_column_and_keeps_the_full_row_hit_target(cx: &mut TestAppContext) {
    let source = "<details>
<summary>This is a deliberately long disclosure summary that has to wrap instead of widening the reading column past its bounds</summary>

Body text.

</details>
";
    let (reader, cx) = open(
        cx,
        PreparedBody::Utf8 {
            text: source.to_string(),
            has_bom: false,
        },
        DocumentKind::Markdown,
    );
    cx.simulate_resize(gpui::size(px(360.), px(400.)));
    frames(cx);
    let document = reader.read_with(cx, |r, _| r.markdown().unwrap().clone());

    let row = cx
        .debug_bounds("markdown-disclosure-summary-0")
        .expect("summary painted");
    assert!(
        row.size.width <= px(360.),
        "the summary row stays inside the reading column: {row:?}"
    );

    // The right end of the row is still a pointer target even though the
    // visible ring hugs the text.
    let far = gpui::point(row.right() - px(4.0), row.center().y);
    cx.simulate_click(far, Modifiers::none());
    frames(cx);
    assert_eq!(
        document.read_with(cx, |d, _| d.disclosure_states().to_vec()),
        vec![true],
        "the whole summary row toggles, not only the focused content"
    );

    let handle = document
        .read_with(cx, |d, _| d.disclosure_focus(0))
        .expect("disclosure focus handle");
    cx.update(|window, cx| window.focus(&handle, cx));
    cx.simulate_keystrokes("enter");
    frames(cx);
    let scale = cx.update(|window, _| window.scale_factor());
    let row = cx
        .debug_bounds("markdown-disclosure-summary-0")
        .expect("summary painted")
        .scale(scale);
    let rings = focus_ring_quads(cx);
    assert_eq!(rings.len(), 1, "one wrapped ring: {rings:?}");
    assert!(
        rings[0].bounds.size.width.0 <= row.size.width.0,
        "a wrapped summary ring never exceeds the reading column: ring={:?}, row={:?}",
        rings[0].bounds,
        row
    );
    assert!(
        rings[0].bounds.size.height.0 > row.size.height.0 * 0.5,
        "the ring wraps the whole multi-line summary: ring={:?}, row={:?}",
        rings[0].bounds,
        row
    );
}
