# Issue status menu and activity loading

On `5ee44cd`, a pointer click opened the Issue status menu at `y=23.5px` while its trigger spanned `19.5–40px`. The panel started at the trigger's top plus its own margin. The Issue activity refresh likewise rendered its spinner before already loaded events. The baseline geometry assertion failed in verification run `832e5fdf`.

The menu now positions the deferred panel from the trigger's bottom-left with the existing gap and window inset. An outside press closes it during pointer capture, so the clicked control can still run its action. A press on the trigger goes through its toggle path. Escape and status selection return focus from the menu to the trigger. The Duplicate editor stays within the menu and keeps its text-input keys.

Initial activity reads show a compact spinner in the activity section. Replacement and continuation show it below the existing events, with the divider still attached to the first event's rail. Activity cache and retry indicators also sit after the list when events are visible. During a pending replacement, the header continues to defer the summary's cached indicator and retry.

`cargo fmt --all -- --check` passed in run `79a76f0d`. `cargo test --locked --bin githux issue_detail` passed all 37 tests in run `961d8442` (15m 11s waiting for the shared build slot, 1m 28s running). The GPUI tests dispatch mouse events to the rendered picker and repository link, check keyboard dismissal, selection and focus, and measure the panel in a narrow viewport. The production Shell test holds the initial response to check the loading state, then checks divider, rail and loader geometry with visible events during continuation and replacement.

The Windows preview used the production Shell with synthetic Issue #42. Input sent to its HWND exercised the trigger, panel padding, a blank outside area, Escape, the already selected status, and the repository link. UI Automation measured the picker 6 screen pixels below the trigger and aligned with its left edge. The repository click left the Issue view. Preview build `3f8a207c` ran for 42s after a 3m 30s slot wait. The owner will visually review the integrated application.

## Proval follow-up

The picker closes when focus moves to another Shell control or when the trigger scrolls completely above the viewport. Focus stays with the newly focused control. If scrolling clips the trigger while it or the picker has focus, focus moves to the Issue reading viewport. The Shell regression opens the command palette from an open picker and dismisses it with Escape. The long-description regression scrolls the trigger out of view, then back to the top, and checks that the picker remains closed. Timeline fixtures now keep the transport gate enabled until the released response appears, so a continuation permit cannot satisfy a later replacement.

Follow-up verification passed formatting (`7860f86f`) and all 37 Issue detail tests (`84619d48`, 4m 13s slot wait, 1m 33s running). Native Windows input confirmed End dismisses the picker when the trigger leaves the viewport and Home returns to the header with the picker closed. A UI Automation focus request for Shell search also dismissed the picker. Windows reported the preview window itself as the focused accessibility element, so the Shell regression covers the Ctrl+K and Escape path. The preview build passed in `ede3c899` (15s slot wait, 39s running).

[Review summary](https://github.com/nocpiun/githux/pull/198#issuecomment-7380804695)

[Issue detail behavior](../issue-detail.md)
