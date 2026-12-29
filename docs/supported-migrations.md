# Supported migrations

What `ecm` can copy or repair, by item type and by path. Updated with every change
to what can be migrated. Milestones: [plan.md](plan.md#7-milestones).

✅ supported · 🟡 partly · ⏳ planned · ✗ not possible or not planned

## Sources and targets

| | As a source | As a target |
|---|---|---|
| **PST** (Outlook data file) | ✅ read-only[^1] | ✗ never |
| **EWS** (Exchange on-premises or hosted) | 🟡 into Graph[^18]; ⏳ M7 the rest | ✅ |
| **Graph** (Outlook.com, Microsoft 365)[^2] | ✅ | ✅ messages; 🟡 the rest |

## Matrix

| Item type | PST → EWS | PST → Graph | Graph → EWS | Graph → Graph | EWS → EWS | EWS → Graph |
|---|---|---|---|---|---|---|
| Received messages | ✅ `ecm plan-pst` | ✅ `ecm plan-pst --outlook-com`[^3] | ✅ `ecm plan` | ✗ | ⏳ M7 | ⏳ M7 |
| Sent messages | ✅[^4] | ✅[^4] | 🟡[^5] | ✗ | ⏳ M7 | ⏳ M7 |
| Large messages | ✅[^6] | 🟡[^7] | 🟡[^8] | ✗ | ⏳ M7 | ⏳ M7 |
| Messages attached to a message | ✅[^27] | ✗[^27] | ✅ in the MIME | ✗ | ⏳ M7 | ⏳ M7 |
| Damaged copies, replaced and quarantined | ✅[^9] | 🟡[^10] | ✅ `ecm plan --after` | ✗ | ⏳ M7 | ⏳ M7 |
| Folders | ✅ | ✅ | ✅ | ✗ | ⏳ M7 | ⏳ M7 |
| Calendar | 🟡 `ecm plan-pim --pst`[^23] | 🟡 `ecm plan-graph-pim --pst`[^19][^23] | 🟡 `ecm plan-pim`[^11] | ✗ | ⏳ M7 | 🟡 `ecm plan-graph-pim`[^19] |
| Contacts | ✅ `ecm plan-pim --pst`[^24] | ✅ `ecm plan-graph-pim --pst`[^23] | ✅ `ecm plan-pim` | ✗ | ⏳ M7 | ✅ `ecm plan-graph-pim` |
| Contact photos | ✅ `ecm plan-pim --pst` | ✅ `ecm plan-graph-pim --pst`[^20] | ✅ `ecm plan-contact-photos` | ✗ | ⏳ M7 | ✅ `ecm plan-graph-pim`[^20] |
| Tasks | ✅ `ecm plan-pim --pst`[^25] | ✅ `ecm plan-graph-pim --pst`[^26] | ✅ `ecm plan-pim`[^12] | ✗ | ⏳ M7 | 🟡 `ecm plan-graph-pim`[^21] |
| Sticky notes | ✅ `ecm plan-notes` | ✗[^13] | ✗[^13] | ✗ | ⏳ M7 | ✗[^13] |
| Inbox rules | ✗[^14] | ✗[^14] | 🟡 `ecm plan-rules`[^15] | ✗ | ⏳ M7 | 🟡 `ecm plan-graph-pim`[^22] |
| Categories | ✗ | ✗ | ✗ | ✗ | ⏳ M7 | ✅ `ecm plan-graph-pim` |
| Contact groups | ✗ | ✗[^16] | ✗[^16] | ✗ | ⏳ M7 | ✗[^16] |
| Safe and blocked senders | ✗[^17] | ✗[^17] | ✗[^17] | ✗[^17] | ✗[^17] | ✗[^17] |

Plans run with `ecm apply` (EWS) or `ecm apply-graph` (Graph), journaled and
resumable. No plan deletes anything for good. Graph → Graph is not planned.

## Checks

| | PST | Graph | EWS |
|---|---|---|---|
| Inventory | ✅ `ecm inventory --pst` | ✅ `ecm inventory --outlook-com` | ✅ `ecm inventory --ews` |
| Audit, verify | ✅ `ecm audit`, `ecm verify` | ✅ `ecm audit --source outlook` | ⏳ M7 |
| Bodies, files and number of attached messages against the PST | — | ✅ `ecm check-content --outlook-com` | ✅ `ecm check-content --ews` |
| Other item types against their source | — | ✅ `ecm check-graph-pim` | ✅ `ecm check-pim`[^24] |
| Trial in `ecm-test` | — | ✅ `ecm fidelity-graph`, `ecm fidelity-graph-pim`[^18] | ✅ `ecm fidelity-test`; `ecm plan-pim --pst --test`[^24] |

[^1]: Opened read-only, checksum checked before and after.
[^2]: Tested on Outlook.com with personal Microsoft accounts. Microsoft 365 uses the
    same API but is untested: it needs an app registration that accepts work or
    school accounts, and `--tenant organizations` or a tenant id.
[^3]: Run with `ecm apply-graph`.
[^4]: A sent item without a sender address gets `--sender`.
[^5]: Outlook.com MIME can name the sender `IMCEAEX-…`: replace it from a PST.
[^6]: Over 25 MB, the message goes first, then each file.
[^7]: Outlook.com refuses messages over about 40 MB.
[^8]: Fetched as MIME and created in one request: the server may refuse it (HTTP 413).
[^9]: `--after` for copies an earlier plan made, `--damaged` for those
    `ecm check-content` found.
[^10]: Only copies `ecm` created; others are left alone.
[^11]: Not copied: series exceptions, attendees of received invitations, secondary
    calendars.
[^12]: Microsoft To Do lists into Exchange tasks.
[^13]: No Graph API is known to read or create sticky notes. Copy their text by
    hand, or keep them in the PST.
[^14]: Kept by the server, not in a PST.
[^15]: Client-only rules come without conditions or actions: recreate them by hand.
[^16]: No Graph API is known to create a contact group of an Outlook.com mailbox.
[^17]: Neither EWS nor Graph exposes them: set them in the web client.
[^18]: Calendar, contacts and photos, tasks, inbox rules and categories: plans
    `ecm plan-graph-pim`, trial `ecm fidelity-graph-pim`.
[^19]: Events go without their attendees: Graph would invite them. Series
    exceptions (removed occurrences, and moved ones with their own time,
    subject and location) are copied by `occurrence` steps. No source at hand
    had any: tested on a hand-made series in the `ecm-test` calendar of
    Outlook.com, one occurrence removed and one moved, read back as planned
    with `ecm check-graph-series`.
[^20]: Outlook.com can move a contact out of its folder when its photo is set
    (12 of 25 in a test, into a folder Graph cannot open): `ecm check-graph-pim
    --plan` finds such copies by id.
[^21]: Into To Do; untested from an Exchange mailbox (the test mailbox had no
    tasks), but PST tasks take the same conversion[^26].
[^22]: Tested on rules moving mail by sender or subject; folders by path, created
    when missing. Conditions and actions Graph lacks are listed.
[^23]: From the PST's calendar, contact and task folders outside Deleted Items,
    or the folders named with `--folder` (an export can keep its calendar in
    Deleted Items). Tested on a PST of 539 calendar items and 166 contacts: a
    trial of 12 items into Outlook.com, all equal to the PST. Series exceptions
    are copied as for an Exchange source[^19]; contact groups are not copied. Items without a
    sub-node tree (no recipient, no attachment), which `outlook-pst` 1.2
    refuses, are read from their node's bytes: 228 of the 640 items of a real
    Outlook.com export.
[^24]: Tested on a PST of 539 calendar items and 166 contacts copied into the
    `ecm-test` folders of an Exchange 2019 mailbox (`--test`, created with their
    class): 531 calendar items and 165 contacts equal to the PST, photos included.
    Exchange rebuilds the display name and file-as of a contact from its name's
    parts when they disagree (1 contact). Meetings keep their attendees only when
    the user organized them; no invitation is sent. Series exceptions
    (removed occurrences, and moved ones with their own time, subject and
    location) are copied by `occurrence` steps: no PST at hand had any, so
    they were tested on a hand-made series in the `ecm-test` calendar, one
    occurrence removed and one moved, read back as planned.
[^25]: Tested on the 35 tasks of a PST copied into the `ecm-test` task folder of
    an Exchange 2019 mailbox (`--test`): status, importance, body, due and
    completion dates equal to the PST. None had a recurrence or a reminder.
[^26]: Into To Do. Tested by a trial of 3 of a PST's 35 tasks (completed, in
    progress, not started; due and completion dates, a body), all equal to the
    PST; the conversion of the 35 was checked in a dry run.
[^27]: Rebuilt from the PST with their own body, recipients, files and attached
    messages, as `message/rfc822` parts of the message. Tested on an Exchange
    2019 mailbox: 7 sent messages with 15 messages attached, read back with the
    same names, bodies and files as intact copies of them. Into Outlook.com they
    are left out, and `plan-pst` lists the messages that lose some.
