# PR diff context directions and panel divider

2026-11-30 · `diff-context-directions` · owner items 8 and 9.

The inner Files changed tree and diff previously reserved a separate 5 px flex item for the resize sash. The patch now starts at the divider, with the original 5 px hit area overlaid on the patch edge. The tree scrollbar stays inside the navigator. The file header and patch viewport share their left edge.

Middle gaps expose Expand down and Expand up. The first gap opens upward toward the beginning of the file and the trailing gap opens downward toward EOF. Each click reveals up to 20 adjacent source lines. Both directions reduce the same half-open interval, preserving the offset established by the patch. Both controls remain available until a middle gap has been filled. Wrapped-list focus follows the remaining gap when its index changes. Immutable blob validation and lazy loading still apply. A line above the display limit blocks expansion from the edge that reached it, while the other edge can still reveal its own adjacent lines.

The Windows verification covers pointer and keyboard dispatch, divider and rendered-row bounds, resizing, both ends of a long gap, exhaustion of small gaps, wrap and copy, and the existing late-response and permission cases. The source regression exhausts gaps with offsets of 700 and 701 lines and compares the complete old and new line sequences.
