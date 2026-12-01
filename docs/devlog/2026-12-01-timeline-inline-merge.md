# Timeline word spacing and merge activity

The baseline used the same flex gap between words as between the avatar and metadata. Commit nodes drew their glyph in the 12px icon box used by other events. A merged PR displayed GitHub’s implicit close as a second state change before head-branch deletion.

Compact event phrases now use the UI font’s space advance between the actor, action, and inline target. The short SHA remains a separate link when its destination is available. Avatars and time labels retain their wider spacing. The commit glyph uses the 16px icon box within the same 24px neutral disc.

PR Conversation hides an adjacent reasonless close when it immediately follows a merge from the same actor at the same timestamp and has no commit target of its own. The shared renderer applies the rule to the assembled timeline before laying out the rail, so a continuation and an existing cached snapshot use the same logic.

Public REST responses confirmed the event shape. Githux PR #141 returned the merge, implicit close and branch deletion on pages 42, 43 and 44 with `per_page=1`. Githux PR #37 returned a standalone close. Homebrew PR #327615 returned an earlier close/reopen and a later merge/close pair. Ripgrep issue #3617 returned a close with a commit reference. [Paginated Githux merge](https://api.github.com/repos/nocpiun/githux/issues/141/timeline?per_page=1&page=42) · [Standalone PR close](https://api.github.com/repos/nocpiun/githux/issues/37/timeline) · [Close/reopen history](https://api.github.com/repos/Homebrew/homebrew-core/issues/327615/timeline) · [Issue close](https://api.github.com/repos/BurntSushi/ripgrep/issues/3617/timeline)

The Windows Shell regression models a merge at the end of page two and the implicit close at the beginning of page three. It checks retained close/reopen and branch deletion rows, the compact spacing beneath the merge circle, the word gaps around the action, and the wider timestamp gap. The same assertions run on the online read and the authorized snapshot reopened offline. Existing mixed activity tests cover standalone Issue and PR closures, avatars, and the painted rail. The Windows `issue_detail --pr` preview includes a merge with a short SHA and the same close/reopen and branch deletion sequence.

- `cargo fmt --all -- --check` passed in runner `d4b10e34`.
- `cargo test --locked --bin githux app::pages::` passed in runner `497ba65c`, with 110 passed and one ignored. Slot wait was 1,923.3s and execution was 91.7s. The preceding run passed the pagination regression and exposed a stale count in the shared cache fixture. The assertion now compares the cached length with the combined page lengths.
