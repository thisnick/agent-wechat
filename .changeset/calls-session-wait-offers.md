---
"@agent-wechat/cli": patch
---

`wx calls session wait --state offered` now matches an incoming call, which arrives as a `call.offered` event. In a conference, `--control-kind` with `--control-value` now also matches a member's microphone or camera in `participant.updated`; `--control-kind` alone still matches only a direct call's `call.control`, as the help now says. A `wait` request with an unknown state, status, membership or control kind is now refused instead of never matching.

`wx calls session hangup` now prints the call's state beside `Ended`, so a cancel the service has not confirmed yet reads `Ended: No` with `State: uncertain`. The JSON output gains a `state` field.

The help for `wait` and `--after` now says that, without `--after` or `--call-id`, events of earlier calls in the session match too.
