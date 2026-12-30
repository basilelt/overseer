# 0045 Who may send commands to a station

Status: accepted (refines 0009, 0016, 0018 and 0019)

## Context
A shared API relays commands from any of its users to any station with `acceptRemoteCommands`, and
lists lines under the owner each station writes on them, which is often a git email rather than an
API user name.

## Decision
- **Requester**: a station runs a command only for its `owner` or a name in `trustedRequesters`,
  both in `<state>/config.json`. The list is empty by default. The station sends both in `hello` and
  `heartbeat`, so the API answers 403 by the same rule before relaying, and there is one list. For a
  station that does not send them (older version) the API accepts its enrolled owner only.
- **Owner of a line**: the API lists a station's lines under the owner the station was enrolled with,
  not the one in the frame, because worktrees may use several git emails. A line started through
  `POST /v1/lines` keeps the owner it was started for. Without an enrolled owner it is `unknown`.
  Stored lines are updated when the API starts and when an admin sets an owner
  (`PATCH /v1/stations/{id}`, no new token).
- **Starting a line** for another owner needs the user in `OVERSEER_API_ACT_FOR_OTHERS`. This is
  the API operator's choice, not the station's: the name shows on another developer's Board.
- **`stations` frame**: only lines of the receiving station's enrolled owner.
- **Socket**: the station token is checked again when the socket is attached and at each frame.
- **Undelivered commands** become `failed` when their requester or station is revoked, or 45 s after
  the request (checked at each sweep and when the station connects). If the station did receive the
  command, its report replaces that status, with a second `command.completed`. The station refuses
  a `requestedAt` more than 5 minutes old, which leaves room for clock differences.
- **Limits**: 16 KiB per line, 10,000 lines per station, 16 MiB per message. At the line limit the
  oldest hung-up lines make room; otherwise lines are skipped and the ack carries a `notice` that
  `sync` prints.
- **Plain HTTP** to another machine needs `--insecure` in `enroll` and `login`; saved enrolments
  keep working with a warning.

## Consequences
- Older stations keep connecting; a station without an owner needs one set once by the admin.
- The API lists one person's lines under one name. The git email stays on the station.
