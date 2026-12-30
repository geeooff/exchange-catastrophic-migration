# AGENTS.md

`ecm`: Rust CLI that audits and repairs an Exchange mailbox after a botched
migration. Sources (read-only): a PST file, an Outlook.com mailbox through
Microsoft Graph, and an Exchange mailbox over EWS for everything but messages
(messages: planned, M7). Targets: Exchange over EWS, and Outlook.com through
Graph (every item type but sticky notes). Public repo: no personal data.

Where to look first:

- [docs/supported-migrations.md](docs/supported-migrations.md): what can be
  migrated from which source to which target, with the command and its limits.
- [docs/plan.md](docs/plan.md): roadmap and design; each milestone says what was
  tested on a real mailbox and what is left (search "Left for").
- [CHANGELOG.md](CHANGELOG.md): what changed since the last release.
- `ecm <command> --help`: what a command does and whether it only reads.

## Layout

- `ecm-model`: item records, folder summaries, property comparison, folder paths.
- `ecm-pst`: read-only PST on Microsoft's `outlook-pst`; full message content and
  its rebuilding as MIME; calendar items, contacts and tasks read whole (`pim`:
  named properties, recipients, photos, embedded exceptions) and the calendar
  blobs (`calendar`: recurrences, time zones).
- `ecm-http`: WinHTTP + NTLM/Negotiate, Credential Manager. Only crate with `unsafe`.
- `ecm-ews`: hand-written SOAP + `quick-xml` tree: folders, items, export (backup),
  details, calendar items, contacts and tasks (listings and whole items), the
  category list; every change in `write`.
- `ecm-graph`: Microsoft Graph (Outlook.com): device code sign-in, mail, calendar,
  contacts, To Do, inbox rules, categories as a source and as a target; every
  change in `write`.
- `ecm-store`: JSON Lines inventories, CSV. `ecm-audit`: matching, defects, plans,
  verification.
- `ecm-cli`: the `ecm` binary, one module per command family. `pst_pim` turns PST
  calendar items, contacts and tasks into what EWS gives for them, so the Exchange
  → Graph conversions and checks take them as they are, and writes them back as
  EWS `CreateItem` XML.

## Rules

- Never write to a source. Never call `outlook_pst::open_store`: it opens the file
  for writing. Use `ecm_pst::PstSource`, which opens the file read-only and shares
  read access only.
- On a target: no hard delete (quarantine instead), and changes only through
  `plan`/`apply`, with the user's go-ahead for each `apply` run.
  - Quarantine run folders and `ecm-test` folders (`--test`) leave only through
    `plan-discard`, into Deleted Items: the user empties it.
  - An `occurrence` step removes or changes one occurrence, only of a series its
    own plan created.
  - Trials (`ecm fidelity-test`, `ecm fidelity-graph`, `ecm fidelity-graph-pim`)
    only create items, only in `ecm-test` containers (and rules, disabled, and
    categories named `ecm-test …`), each run with the user's go-ahead.
  - The one command that deletes: `ecm clear-graph-test`, in Outlook.com, where
    what the trials created has no Deleted Items to go to. Only containers
    named `ecm-test`, disabled rules and categories named `ecm-test …`, and the
    contacts a plan's journal names; with the user's go-ahead, after a
    `--dry-run`.
- Plans only move items `ecm` put where they are: migration debris at the top of the
  target mailbox, and items an applied plan moved or created (`--after`,
  `plan-park`).
- Never track mailbox data or private notes. Exceptions: fixtures under
  `crates/*/tests/fixtures/`, each named in that folder's `README.md`. Private notes and
  config go in `*.local.*` files, which are gitignored.
- Credentials: generic Credential Manager entry `ecm:<host>`. Never in code, files,
  command-line arguments or logs.
- `unsafe` only in `ecm-http`, each block with `// SAFETY:`.
- Prefer official Microsoft crates (`outlook-pst`, `windows`).
- Tests use synthetic data only. Test EWS with `FakeTransport` replaying canned SOAP.
- Docs and code in English. Talk to the user in French.

## Workflow

- Before a commit: `.\scripts\build.ps1` (fmt, clippy and rustdoc with warnings as
  errors, tests, doc links, no data tracked). `build` adds a release build. CI runs
  the same script on `windows-latest`.
- One branch and one PR per milestone. `main` is protected (required check `build`).
  Dependabot merges compatible crate updates on its own.
- Releases: bump the workspace version and date its `CHANGELOG.md` section in the
  release commit; `.\scripts\build.ps1 release` then zips into `dist\`. A tag
  `vX.Y.Z` makes `release.yml` rebuild, attest (`actions/attest`) and publish the zip
  with its checksum: tag only with the user's go-ahead.
- Agents may push branches, open PRs, fix CI failures and enable auto-merge
  (`gh pr merge --auto --merge`). Never bypass a required check or the ruleset.
- A change that adds, extends or limits what can be migrated (an item type, a source,
  a target, a limit) updates [docs/supported-migrations.md](docs/supported-migrations.md)
  in the same pull request. A test fails when the page names a command or flag that
  does not exist.
- Commit only when asked. Messages say what and why, ending with the
  `Co-Authored-By` line.

## Working on a real mailbox

- Read first: every command that only reads says so in its help. A check exists
  for each kind of write (`check-content`, `check-pim`, `check-graph-pim`,
  `target series`, `check-graph-series`, `clear-graph-test --dry-run`).
- Write in small steps: `--dry-run`, then `apply --limit 2` or `3`, check the
  result, then the rest. Real servers answer what canned answers do not: three
  defects were found this way, each on two or three test items.
- An unexpected result means stop: read it, explain it, check with a read-only
  command, and only then run again. A run repeated without that deleted the same
  test contacts twice.
- A command that signs in to Outlook.com prints a device code and waits: pass
  the address and the code to the user at once (15 minutes), one sign-in per
  command. With `--pst`, the code comes after the PST is read (minutes).
- A PST is read twice more for its checksum, before and after: a command on a
  large PST over a network share takes minutes before it prints anything.
- Before a commit, look for personal data in the staged diff (names, addresses,
  paths, subjects), not only in file names.

## Gotchas

- `quick-xml` (0.42, 0.43): text comes from `xml10_content()`, and entities arrive as
  separate `GeneralRef` events.
- `windows` (0.62 to 0.101): `WINHTTP_AUTH_SCHEME_*` are newtypes: use `.0`.
- OVH EWS: Exchange 2019 (15.2), NTLM/Negotiate only. Send
  `RequestServerVersion` `Exchange2013_SP1`.
- Graph with personal accounts: `/me` needs the `User.Read` scope, or Graph answers a
  bare `401 UnknownError`. Folder names come back in the account's language
  (Outlook.com: English).
- Read-only probing from an OWA session: POST to `/owa/service.svc?action=X&EP=1`
  with the `X-OWA-CANARY` header (from the cookie) and the JSON body in
  `X-OWA-UrlPostData`. Opening a mail in OWA marks it read: avoid that.
- EWS `CreateItem` from MIME answers `ErrorObjectTypeChanged` when Exchange turns the
  MIME into another type (meeting request); `t:Item` does not help. Graph access
  tokens last about an hour: long runs ask for `offline_access` and renew in memory.
- Migration copies can look healthy and still be damaged: emptied bodies (detected
  with the EWS `item:Preview` and Graph `bodyPreview`), duplicated recipients, and
  attachments where every LF byte became CRLF. Never trust them: replace them.
- OVH EWS refuses requests near 100 MB (HTTP 413): messages over 25 MB are created
  without their files, then one `CreateAttachment` each. A `CreateAttachment` right
  after another on the same item can answer `ErrorIrresolvableConflict` (change key),
  through EWS and through Graph upload sessions alike: it passes after a pause.
- Graph as a target: a message created from MIME stays a draft, gets the current
  time as received date, and has addresses of the account's aliases rewritten to
  its primary one. Create it from JSON instead, with `singleValueExtendedProperties`
  set at creation: `Integer 0x0E07` (flags, read and not a draft), `SystemTime
  0x0E06` and `0x0039` (received, sent), `String 0x007D` (Internet headers). A file
  sent inline (with a Content-ID) is hidden from the files: inline only when the
  HTML shows it (`cid:`). Requests take about 4 MB: larger files go through upload
  sessions; Outlook.com refuses messages past about 40 MB. A device code expires
  after 15 minutes. Graph pages a folder's messages by offset: a message removed
  during the listing makes another slip between pages, so inventories read the
  ids again.
- An occurrence of a series is found by the time its pattern places it: in
  EWS, by the series' `UID` in a `CalendarView` of a day around it (an occurrence
  has its own item id); in Graph, among `/events/{id}/instances`. Deleted Items
  takes one folder of a name: `MoveFolder` of a second `ecm-test` answers
  `ErrorMoveCopyFailed`, so each is renamed after its parent first. The same
  holds for a mail folder through Graph.
- Graph `DELETE` of a contact moves it to Deleted Items, where its id stays
  valid: a second `DELETE` removes it for good, so check `parentFolderId`
  first. Outlook.com refuses to delete a contact folder that holds contacts
  (`ErrorCannotDeleteObject`), and can refuse it empty too: `POST
  …/permanentDelete` works then, but would take what the folder holds, so read
  that it is empty first.
- EWS `CreateItem` for a completed task: write `CompleteDate` and no `Status`.
  Exchange applies the elements in order, and `Status` `Completed` after the date
  sets it to the current day.
- EWS `CreateItem` for calendar items: `SendMeetingInvitations="SendToNone"`, elements
  in schema order, local times with `StartTimeZone`/`EndTimeZone` (Windows ids). Read
  each Graph event again with `Prefer: outlook.timezone` in its own zone. The other
  way, Exchange 2016+ `AllProperties` gives `StartWallClock` and `StartTimeZoneId`
  (UTC can be `tzone://Microsoft/Utc`): Graph takes them as is.
- Graph as a target for other types: an event created with attendees invites them,
  so they are left out. A contact photo is `PUT` on
  `/contactFolders/{id}/contacts/{id}/photo/$value` and comes back byte for byte.
  Test rules go disabled and after the mailbox's own (`sequence`). The EWS master
  category list is the calendar folder's `CategoryList` user configuration (XML,
  base64); Outlook's color index *n* is Graph's `preset`*n*, -1 is `none`.
- Outlook.com can move a contact into a folder Graph cannot open when its photo is
  set: list a folder, then read the copies a plan made by the ids in its journal.
  Graph pages events and contacts by offset too: read the ids again. It gives an
  all-day event's days as set, in UTC: compare such events by day.
- PST calendar items, contacts and tasks: named properties have a different id in
  each file (the store's name-to-id map); `outlook-pst` 1.2's `lookup_guid` forgets
  the GUID stream starts at index 3. Export PSTs carry no default folder ids, and
  one kept its whole calendar in Deleted Items: name it with `--folder`. A zone is
  a `TZDEFINITION` whose name may be a Windows id, an IANA name, a display name or
  "Customized Time Zone": match its rules by the days the time changes. An all-day
  event without a zone keeps local midnight in UTC (23:00 for Paris).
- `outlook-pst` 1.2 refuses a message without a sub-node tree (most tasks and
  contacts of an Outlook.com export), and drops the properties written after one
  whose type it does not know (`PtypServerId`). `ecm-pst::raw` reads a node's own
  properties from its bytes; in a data tree every block but the last holds 8,176
  bytes. Neither can it open an attached message ("Missing PidTagAttachMethod",
  or a `Null` data object): it stops at the object property and looks for its
  node among the message's sub-nodes, where it is below the attachment's own.
  `ecm-pst::embedded` reads those. To check `raw` against a real PST: `ECM_TEST_PST=file cargo test -p ecm-pst
  raw_reading_agrees -- --ignored --nocapture`.
- `compressed_rtf::decompress_rtf` gives each byte as the character of the same
  number: turn it back into bytes, never `as_bytes()`. HTML bodies, in `PR_HTML`
  or encapsulated in RTF, can be UTF-8 whatever code page the item names.
- A debug build of `ecm` needs more than the 1 MB main thread stack Windows gives:
  `main` runs the command on a 16 MB thread.
- `GetInboxRules`/`UpdateInboxRules` answer without `ResponseMessages`. Graph returns
  client-only Outlook rules (alerts) with `actions` and `conditions` null.
- The migration also mangled sent dates (day and month swapped, seconds lost, hours
  shifted) and rewrote Message-IDs (`…@gra-omtapp10`). Outlook.com MIME of sent items
  can name the sender `IMCEAEX-…@…prod.outlook.com`. A PST message with only a
  compressed RTF body is rebuilt from the HTML or text the RTF encapsulates
  ([MS-OXRTFEX]), else from the RTF's text; a PST `PR_HTML` can be `Null`, and a
  message with no body at all (only attachments) is still rebuilt.
