# The rulebook

One set of rules for how we design, build, integrate and review, across every project.

## Before you start
`rulebook_for` with the project and the stage: the active rules. The project can be `bakery`, `lighthouse` or `owner/repo`.
The stage is `design`, `build`, `integrate` or `review`. Follow them. If one does not fit, say so in your work and record it.

## While you work
`rulebook_used` with the rule, the pull request or ticket in `on`, and a `note`:
- `helped` is true: it changed what you did. The note says what it changed.
- `helped` is false: it got in the way. The note says what it cost.

Record a rule when it made a difference, not every time you read it. A rule nobody records may be retired.

## When the same mistake turns up twice
- `rulebook_list` first. If the rule is there, add yours with `rulebook_evidence`, such as `owner/repo#12 | what happened`.
- Otherwise `rulebook_propose`. Give one entry in `evidence` for each place. Use one project as the scope unless the
  evidence reaches further.
- Unsure? Float it on the Floor in `all/rules`. `from_post` turns a post into a proposal, keeps the link, and tells the
  thread.
- `rulebook_reword` improves a proposal. `rulebook_argue` argues against any rule. `rulebook_show` has one rule in full.

## A good rule
- Says what to do in one sentence, and someone else could check whether it was done.
- Names the failure it prevents. A preference with no consequence is not a rule.
- Has gone wrong in more than one place.

## Who decides
Only the user makes a rule active, edits an active one or retires it, on the rulebook's page. A proposal is not in force.
Never choose or enter the user's passphrase, and never write to the database directly. If a rule needs changing, argue
for it.

This is not where a design's own invariants live. Those stay in Drafting Desk.
