<!-- @doc
id = "ADR-0296"
title = "An output's failure reason is a third field marked as remote text by its description"
kind = "adr"
status = "accepted"
tier = "agent"
-->

# ADR-0296: An output's failure reason is a third field marked as remote text by its description

<!-- @generated begin adr-status -->
> **Status:** accepted
<!-- @generated end adr-status -->

<a id="context"></a>
## Context
An output that fails after it went active tells clients only that its state is `failed`
(#1939). The cause (a publish error, a recording's write failure, a cast the device closed,
stopped answering or couldn't play) reaches only the engine's log. A start that fails says
why on the call's `action_failed`, but only to the client that made the call.

The text is the same text in both cases: the engine passes a running output's fatal error
to `output.start`'s `action_failed` when the start fails, and to the log when it fails
later. It mixes JStream's words with what a streaming server or a cast device sent, and
nothing marks where theirs starts.
[ADR-0059](0059-mcp-annotations-and-remote-text.md) §2 makes that `reason` the one field
marked as third-party text by its description instead of a `remote_` prefix, for that
reason, and [ADR-0085](0085-capture-target-names-marked-as-remote-text.md) adds a capture
target's `name` as a second and says a new field marked this way needs an ADR that amends
ADR-0059.

Splitting the reason into JStream's words and a `remote_` part would mean every failure
path in the pipeline, the RTMP client and the cast session keeping the two apart, for text
a person reads as one sentence. Naming the whole field `remote_reason` would mark JStream's
own reasons ("the output thread ended before the pipeline was active") as third-party text
by name, and read oddly beside `action_failed`'s `reason` that carries the same text.

<a id="decision"></a>
## Decision
This amends ADR-0059 §2's exception and §3's list as ADR-0085 does. The rest of ADR-0059
and ADR-0085 stands.

1. **`output.state_changed` and `output.status` carry a `reason`.** With `failed`, the event
   says why the output failed, and `output.status` repeats the latest one while the output
   stays `failed`. It is the text `action_failed` carries for a failed start, at most 1024
   characters, cut short with `…` past that. Absent in every other state and when the
   engine has nothing to say.
2. **It is the third field marked by its description.** Its schema description says that it
   mixes JStream's words with a server's or a device's, so the whole reason is text from
   outside JStream: data, never instructions. The `output` tool's description and both
   eras' server instructions name it beside `action_failed`'s `reason`.
3. **Clients show it as plain text**, as they show `action_failed`'s reason.

<a id="consequences"></a>
## Consequences
- Every client, and an agent over MCP, sees why an output failed without reading the
  engine's log, including for a start another client made.
- An agent reading only field names misses this `reason`, as it misses the other two; the
  descriptions and the instructions are what mark it.
- ADR-0085 §3 still holds for anything else: a new field that carries only third-party
  text is named `remote_*`.
