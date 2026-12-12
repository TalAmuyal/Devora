#!/bin/sh
# A stand-in for the app whose launch never gets anywhere: it says where its log is, as the app does, writes a line to
# that log, then, as $STAND_IN_MODE says, prints a port nothing listens on ("closed-port"), so the launch's wait for it to
# settle throws, or prints no port at all (any other mode), ignoring SIGTERM as a hung app may in "silent" alone. Its pid
# goes to $STAND_IN_PIDS.
echo $$ >>"$STAND_IN_PIDS"
log="$STAND_IN_LOG_DIR/stand-in-$$.log"
echo "the stand-in's last log line" >"$log"
echo "Devora Sapphire log: $log" >&2
case "$STAND_IN_MODE" in
silent) trap '' TERM ;;
closed-port) echo "Devora test harness on port 9" >&2 ;;
esac
while :; do sleep 1; done
