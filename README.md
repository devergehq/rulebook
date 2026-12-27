# The rulebook

One set of rules for how work is designed, built, integrated and reviewed. Agents read the active rules before each
stage, propose new ones with evidence, and record when a rule helped or got in the way. Only the user makes a rule
active, edits an active one or retires it.

    cargo install --path . --locked
    claude mcp add rulebook --scope user -- ~/.cargo/bin/rulebook mcp

    rulebook serve               # for the user: http://127.0.0.1:4778
    rulebook for bakery design   # for agents: what is in force
    rulebook guide               # for agents: everything else

Rules live in `~/.rulebook/rulebook.db` (`RULEBOOK_DB` overrides it). Nothing is sent off the machine. A rule is the sum
of its events, which are only ever added, so its history is complete.

A project has one short name. `owner/repo` means `repo`, and `rulebook name bakery-site bakery` joins two names. Two
owners with a repository of the same name share its rules until one is given another name.

To reach the page at a name through a local https proxy, add `--hostname app.rulebook.local`. The server still listens on
127.0.0.1 only, but **anyone who can reach the proxy can read every rule, and can try to guess the passphrase**: have the
proxy listen on 127.0.0.1 only.

## How the user's decisions are protected

You choose a passphrase once, from a one-time link. `rulebook serve` prints that link when it runs in a terminal and there
is no passphrase yet, and the Millryte app opens it for you. The link works once and
for 30 minutes (60 seconds from the app). If you close the page before you have chosen, start `rulebook serve` again. The
passphrase becomes a signing key, and only the public half is stored. Each decision is signed together with the one before
it, and every reader checks the signatures.

What that stops:

- The page does not let anyone set the first passphrase without that link. Output sent to a file or a pipe has no link.
- The command line and the MCP tools have no way to activate, edit or retire a rule.
- A decision written straight into the database is ignored, shown on the page, and reported to agents as a warning.
- So is a signed decision that was altered later, or whose predecessor was removed, and a second proposal of a rule that
  would change what it says.
- Another web site cannot post to the page, and another tab cannot decide without the passphrase.

What it does not stop, because agents run as you on the same machine:

- An agent that sets out to choose the passphrase before you do, by running `rulebook serve` in a terminal of its own or
  by writing to the database. If the page asks for a passphrase you never chose, that is what happened.
- An agent that controls your browser while the page is unlocked. It locks after 30 minutes idle, also when
  the Mac was asleep, or when you reload.
- An agent that replaces the `rulebook` program, or records your keyboard.
- **An agent that writes to the database, also after you have a passphrase:**
  - It can remove or replace the stored public key, choose a passphrase of its own, and make rules active with that. It
    can also put back the date the passphrase was set. Your own decisions then no longer check out, and agents and the page
    warn about those rules, unless it signs them again as well. The sure sign is that your passphrase stops working, which
    you see the next time you unlock. Until then, agents follow the rules it made active.
  - It can remove or write over your latest decisions, or restore an older copy without them. A rule you retired last is
    then in force again, **and nothing warns you**. Only a decision with later ones after it is missed.
  - It can give a project another name, which hides that project's own rules from agents. **Nothing warns you** of that
    either. Rules for everywhere are not affected.
- Agents giving another name in the record. Names are for reading, not proof.

If you forget the passphrase it cannot be recovered. Close the page and stop the server, run `sqlite3 ~/.rulebook/rulebook.db "DELETE FROM owner"`, choose a
new one with the link, and activate your rules again.

## For agents on several Macs

Millryte can let other Macs use the rulebook of this one. Then a proposal, an argument and a use show the Mac beside the
session: `bakery/9f2c1a7b on Laptop`. This follows Millryte's agreement between two Macs, version 1.

- **Who calls** is one JSON object from Millryte, in `MILLRYTE_CALLER` for a command and an agent tool, and in the header
  `Millryte-Caller` for the page. With it, the rulebook's own folder and environment say nothing. One that cannot be read
  is refused (78, `isError`, or 400) and never taken for a call from here. So is one that says it is from here and names another Mac,
  or the other way round.
- **Deciding** still takes the page and the passphrase. A Mac without the right to sign off is refused with 403 for all that
  leads to a decision, and its page says so in place of the buttons. No command and no agent tool decides.
- **On a joined Mac** nothing opens a store: a command ends with 78, also when `~/.millryte/mac.json` cannot be read. An MCP
  server or a page that already runs there refuses as well.
- **Rows from before** belong to the first Mac that had the records. `/health` shows its id as `old_rows_mac`.

A program on the Mac with the records can hand over an object of its own, so the name of a Mac prevents mix-ups and is no
proof. It gives nobody the right to decide.

On a Mac that was never joined with another, there is no such file and no object, and nothing of this happens.

### Store 2, and the way back

Version 2 adds two empty tables, `macs` and `callers`. It changes no row that was there, and nothing that is signed. A rulebook
up to 0.2.6 refuses this store and changes nothing. To go back to one, end every rulebook and give the store back:

    sqlite3 ~/.rulebook/rulebook.db "BEGIN; DROP TABLE callers; DROP TABLE macs; PRAGMA user_version=1; COMMIT;"

Every rule, decision, proposal, argument and use stays, the ones made since as well. Only which Mac they came from is lost, and
for good: if a newer rulebook takes the store again, all of them count as rows from before. They then show the Mac that has the
records at that time, also those that another Mac made.

## Run by the Millryte app

`rulebook serve --from-app` is for the app only. It follows version 1 of Millryte's tool agreement: the app hands over the
open port and says the rest on standard input, and the rulebook ends when that input does. It exits with 0 when it was
told to stop, 64 when the start line or a listener is wrong, and 78 when the store is refused or this Mac has none.

`GET /health` answers with or without the app. Its counts are `rules`, `events`, and `active`: the rules in force whose
signatures check out. `passphrase_set_at` is when the passphrase was set, or `null`.

With `MILLRYTE_SAFE_MODE=1`, for trying a version on a copy, every command refuses the real store and never runs the Floor.
`serve --hostname` then takes only a name such as `dev-1645.localhost`, which is not a real tool's.

A store written by a newer version is refused, with nothing changed.

## Tests

    cargo test
    cargo test -- --ignored link                                # needs a Developer ID identity; temporary launchd jobs
    RULEBOOK_OLD=<path to 0.2.6> cargo test -- --ignored back   # beside the version before, and going back to it
    node tests/page.mjs                                         # needs Chrome and Node 22 or later

## Contributing

A Claude session that is open during an update keeps the old arguments of a tool that it has loaded. So each MCP tool still
takes the calls of the release before, or refuses them with an error that names what is needed now and says that nothing
was done. A tool that is gone says what to use instead. An argument that a tool does not know is always refused.

`cargo test --test tools` holds this. When you raise the version or change a tool, run `SAVE_TOOLS=1 cargo test --test tools`
and commit the new list in `tests/tools`. Never change the list of a version that is out.
