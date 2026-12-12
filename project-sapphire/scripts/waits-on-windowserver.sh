#!/usr/bin/env bash
# Exits 0 when, in any of the `sample` outputs given (or stdin, without any), the main thread had a WindowServer call (a
# SkyLight frame) on its stack in every one of its samples: the app was waiting on WindowServer the whole time. The
# acceptance harness (support/launch-evidence.ts) and the UI test watchdog (ui-test-watchdog.sh) judge a stall by it.
# Usage: waits-on-windowserver.sh [sample file...]
# The main thread's sample count, then a SkyLight frame on its stack with that count. Per file, as one file may show it
# while another doesn't.
status=1
for file in "${@:--}"; do
	awk '/Thread_[0-9]+ +DispatchQueue_1: com\.apple\.main-thread/ { total = $1; main = 1; next }
		main && /Thread_[0-9]+/ { main = 0 }
		main && $0 ~ ("^[ +!:|]*" total " ") && /\(in SkyLight\)/ { found = 1 }
		END { exit !found }' "$file" && status=0
done
exit "$status"
