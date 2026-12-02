# Issue and PR activity continuation

2026-12-02 · `activity-scroll-continuation`

Issue detail and PR Conversation continue their GitHub REST timeline at the bottom of their own vertical viewports. Ordinary comments, reviews and other events share the validated timeline cursor. The shared `scroll::on_viewport_end` hook checks the laid-out, visible viewport and defers the request. Detail supplies the end of its flowing document from the native scroll range, including the bottom inset. This also fills a short viewport. Wheel motion, scrollbar drag and focused scrolling keys all update the same scroll handle.

The existing request generation, account checks, cache authorization and write-intent checks govern the continuation. In-flight work and append errors suspend automatic requests. The append footer presents the loading spinner or a scoped retry. Issue keeps its heading height stable while appending, so the scroll offset and the existing rows stay in place. A saved partial timeline keeps its provenance until an online first page replaces it. Files changed keeps its existing pagination. [Issue detail](../issue-detail.md) · [PR Conversation](../pr-conversation.md)

## Verification

On base `d47fc326`, replacing the Issue fixture's button click with viewport input reproduced the missing second page. The test timed out waiting for comment 302 in local verification run `c8e341e1`. The updated Shell fixture holds page two while repeated wheel input reaches the bottom, checks the native offset and existing row position after append, scrolls the exhausted cursor, then switches targets during a further held request. The PR fixture starts its continuation with End, sees a 503 and retries the same cursor. The Issue view fixture exercises the real thumb and scoped retry. Related coverage includes short activity, cached replay, access denial, status writes and independent Files changed pagination.

With the shared viewport hook, the Windows format check passed in run `ad596111`. The Shell, Issue detail, relative-date and shared scrollbar tests passed in run `232e1a7f` with 74 passed and one ignored baseline benchmark. The command ran for 103.5 seconds after a 113.7-second slot wait. The scrollbar test waits for the native thumb to reflect the resized viewport before pressing and dragging it.

The Windows native Shell preview used the existing synthetic Issue #42 and PR #5. The example build passed in run `4ec6ad71`, with 37.3 seconds executing and 619.2 seconds waiting for the shared Cargo slot. Windows wheel messages sent to the preview at 1180 × 660 physical pixels moved each viewport from its start through its middle to the second page. Issue showed the page-two comment next to page-one activity. PR showed the page-two merge and branch-deletion events with its title and tabs pinned. Further wheel input yielded identical final frames for both pages. The keyboard and thumb scenarios use the GPUI test platform. The preview uses synthetic accounts and data.
