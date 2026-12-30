gpui: Page-sized wheel scrolling keeps three lines of overlap by default.
Applications can configure this through `PageScrollSettings`; set
`page_scroll_overlap_lines` to `0` to preserve exact-viewport scrolling.
