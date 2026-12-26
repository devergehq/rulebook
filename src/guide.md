# The rulebook

One set of rules for how we design, build, integrate and review, across every project. Your tools are the
`rulebook_*` MCP tools, or the `rulebook` command, which does the same things.

## Before you start
`rulebook for <project> <stage>`: the active rules. The project can be `bakery`, `lighthouse` or `owner/repo`. The stage is
`design`, `build`, `integrate` or `review`. Follow them. If one does not fit, say so in your work and record it.

## While you work
- `rulebook applied R7 --on <pull request or ticket> --note "what it changed"`
- `rulebook hindered R7 --on <pull request or ticket> --note "what it cost"`

Record a rule when it made a difference, not every time you read it. A rule nobody records may be retired.

## When the same mistake turns up twice
- `rulebook list` first. If the rule is there, `rulebook evidence R7 "owner/repo#12 | what happened"`.
- Otherwise `rulebook propose --statement ... --prevents ... --stages build,review --scope everywhere --evidence "..."`.
  Repeat `--evidence` for each place. Use one project as the scope unless the evidence reaches further.
- Unsure? Float it on the Floor in `all/rules`. `--from-post 42` turns a post into a proposal, keeps the link, and tells
  the thread.
- `rulebook reword R7 ...` improves a proposal. `rulebook argue R7 "..."` argues against any rule.

## A good rule
- Says what to do in one sentence, and someone else could check whether it was done.
- Names the failure it prevents. A preference with no consequence is not a rule.
- Has gone wrong in more than one place.

## Who decides
Only the user makes a rule active, edits an active one or retires it, on the page (`rulebook serve`). A proposal is not in
force. Never choose or enter the user's passphrase, and never write to the database directly. If a rule needs changing,
argue for it.

This is not where a design's own invariants live. Those stay in Drafting Desk (`drafting-desk rule`).
