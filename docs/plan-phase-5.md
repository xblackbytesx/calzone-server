# Phase 5 plan: invitations and free/busy

Goal: a household member can receive an invitation from anyone (Google,
Outlook, Thunderbird, another CalZone person), answer it, and invite
others, without Google Calendar. Inside the household, invitations need
no mail at all, and the inviter sees when the others are busy.

Done when (roadmap): the household answers and sends real invitations
from CalZone for a few weeks, and nobody needs Google Calendar for them
(`docs/leaving-google.md` step 6).

Pulled ahead of phase 3 on 2026-11-20 (decision 58). The household test
(4b step 7) is not blocked by it and runs alongside. The contract is
`AGENTS.md` (decisions 5, 8, 9, 20, 21, 46, 58); this plan does not
override it.

## In scope

- **CalZone sends and reads no mail** (decision 58). Invitations come in
  as a file the person opens in CalZone (the phone's mail app, or an
  upload on the web). Replies and invitations go out through the
  person's own mail app, from their own address, so answers come back to
  them.
- **Answer an invitation:** Accept, Maybe, Decline, for the series or one
  occurrence; or "record my answer only" when the mail program already
  answered (Gmail's own buttons).
- **Updates and cancellations:** a newer copy of the same invitation
  updates the event; an older one is ignored and says so. A cancellation
  marks the event or occurrence canceled; the person removes it.
- **Invite others:** guests on one's own events (contacts autocomplete),
  then "Send invitations", "Send update" or "Send cancellation".
  Guests' answers, opened in CalZone, show next to each guest.
- **Inside the household:** an invitation to a CalZone person's address
  lands in their calendar as "needs an answer", and their answer lands
  on the inviter's event, through the server, no mail.
- **Free/busy, household only:** while adding household guests, their
  busy times show (no titles), for those who allowed it.

## Out of scope

Reading a mailbox or sending mail from the server (decision 58); CalDAV
scheduling (RFC 6638 inbox and outbox: DAV clients keep sending their
own mail, as now); counter-proposals, REFRESH, delegation, rooms and
resources (shown as "open this in your mail program"); Outlook's
`winmail.dat`; free/busy for or from outside people (busy-only feed
links cover that, decision 24); invitations for tasks.

## How it fits

```
 mail app ─(.ics)─► app / web "open invitation" ─► core itip: check, apply
                                                        │
 mail app ◄─(reply.ics, To: organizer)── app / web ◄────┤
                                                        ▼
                     store / sync API / domain ── server: household
                                                  delivery + free/busy
```

## Rules the core keeps (`calzone_core::itip`)

- **Methods:** REQUEST, CANCEL and REPLY are applied; PUBLISH is a plain
  "add to calendar"; the rest are refused by name.
- **Newer wins:** by SEQUENCE, then DTSTAMP, per occurrence (Google sends
  one-occurrence updates as their own REQUEST).
- **Who may change what:** a REQUEST or CANCEL changes a stored event
  only when its ORGANIZER matches the stored one; a REPLY only when the
  stored ORGANIZER is one of the person's addresses and the sender is a
  listed guest. A UID that matches an unrelated event is a refusal, not
  an overwrite.
- **The guest's copy:** title, time, place and notes are the organizer's
  and read-only in our editors (an edit would be lost on the next
  update and the organizer never learns it). The person's answer and
  their own layer (reminders, color, decision 8) are theirs and survive
  every update. Unknown properties (`X-GOOGLE-*`) are kept (invariant:
  lossless).
- **Made files:** a REPLY carries the UID, RECURRENCE-ID when one
  occurrence, the invitation's SEQUENCE, ORGANIZER, and only the
  replier's ATTENDEE. A REQUEST bumps SEQUENCE when time, place or
  repetition changes, not for a title typo.

## Step 0: spike S7, mail apps and the big providers (decide first)

The unknown is whether an `.ics` sent as an attachment from an Android
mail app is understood. I make a set of files (REQUEST new, REQUEST
update, one-occurrence update, CANCEL, REPLY accept and decline); the
owner sends them from the phone's mail app to a Gmail and an
Outlook.com address, and back, and notes:

- Does Gmail / Outlook show it as an invitation with buttons, or as a
  plain attachment? Does Google apply a REPLY attachment to the
  organizer's event?
- Which MIME type and file name the mail app uses, and whether a
  `METHOD` survives.
- Which mail apps offer "open with CalZone" for a received invite, and
  what file the app gets (Gmail's, Outlook's, Thunderbird's invitations).

Result becomes decision 59: what the mail text says, the file name, and
whether replies need the human-readable "Accepted: ..." text as the
fallback the organizer reads. Real received invitations go into
`fixtures/private` (confidential, as the Baikal export).

## Step 1: the core

`calzone_core::itip`: parse and classify a file, apply REQUEST, CANCEL
and REPLY to a stored object, make REPLY, REQUEST and CANCEL, the guards
above. Merge (decision 46) treats PARTSTAT of one's own ATTENDEE as one
field. Tests on synthetic Google, Outlook and Thunderbird shapes, then
the private fixtures from S7; the household corpus must come through
unchanged when no invitation touches it.

## Step 2: the server

- **My addresses:** Settings, Account, "My email addresses" (declared,
  unique across the server, case-insensitive; migration 0015). Without
  one, a person cannot be found in an invitation; the invite page says
  so instead of guessing (decision 58).
- **Calendar for invitations:** a per-person setting, the first own
  calendar by default.
- `domain::invitations`: open (check, show), answer, record only; the
  guest-copy lock as an object-level rule next to `objects::lock`.
- **Household delivery:** a write to an event whose ORGANIZER is the
  writer's address, with guests that are CalZone addresses, writes or
  updates their copy in their invitation calendar in the same
  transaction (both change logs bump); their answer updates the
  organizer's copy the same way. Every door gets it (web, sync API,
  DAV).
- `/api` and the sync API carry the invitation state; the sync API
  version stays, new fields are additive.

## Step 3: the web

- "Open an invitation": upload or drop an `.ics`; shows what, when, who,
  what it changes, and clashes with the person's own calendars. Answer,
  then download `reply.ics` with a `mailto:` to the organizer (subject
  filled in), or "record my answer only".
- Guests in the editor with contact autocomplete; guest chips with their
  answer; "Send invitations / update / cancellation" gives the file and
  a `mailto:` with every guest.
- "Needs an answer" in the calendar page (household invitations).

## Step 4: free/busy in the household

- Setting "Who sees when I'm busy": nobody (default), people I share a
  calendar with, everyone on this server. Declared, not inferred.
- Busy times from all the person's calendars: no titles; transparent,
  declined and canceled left out; expanded by the core only.
- The web editor shows the busy rows of household guests for that day.

## Step 5: the app

- Intent filters: VIEW and SEND for `text/calendar`, `application/ics`
  and `.ics` files. The invitation screen works offline against the
  store; the answer is a normal pending edit.
- Reply and invitations via `ACTION_SEND` to the mail app: To, subject,
  text and the file through a FileProvider.
- Guests in the editor, a "needs an answer" notice on the agenda,
  household busy times (online only).
- The bridge: ORGANIZER and guests into `CalendarContract.Attendees`
  read-only, in DAVx5's format (decision 49), so other apps show them.

## Step 6: living with it

The household answers and sends real invitations for a few weeks; the
Google safety-net subscription (`docs/leaving-google.md` step 5) shows
what CalZone missed. Fixes, a release, then Google can go.

## Exit criteria

1. The suites pass, including the guards (a forged ORGANIZER, a stale
   SEQUENCE, a UID clash) and the household corpus unchanged.
2. Invitations from Gmail and Outlook open in CalZone on the phone and
   the web, and the organizer sees the answer.
3. A CalZone invitation reaches Gmail and Outlook guests, and their
   answers update the guest chips.
4. Household invitations and free/busy work with no mail.
5. A few weeks of real use with the safety net quiet.

## Needed from the owner

- S7 on a phone with real Gmail and Outlook.com accounts.
- A few real received invitations (`.ics` from mails), for
  `fixtures/private`.
- Device checks after step 5, and step 6 with the household.
