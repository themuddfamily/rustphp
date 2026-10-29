#!/bin/sh
# A local protocol peer, not a remote service. Its descendant must retire with
# the owned transport, including when the peer ignores the shutdown message.
sleep 300 </dev/null >/dev/null 2>&1 &
owned_child=$!
printf '%s\n' "$owned_child" > "$PREVIEW_LOG.pid"
trap 'kill "$owned_child" 2>/dev/null; wait "$owned_child" 2>/dev/null; printf stopped > "$PREVIEW_LOG.stopped"' EXIT
printf '{"ready":true}\n'
while IFS= read -r message; do
    printf '%s\n' "$message" >> "$PREVIEW_LOG"
    case "$message" in
        *'"kind":"stop"'*) break ;;
        *'"kind":"heartbeat"'*) printf '{"ok":true}\n' ;;
        *) printf '{"data":"%s"}\n' "$PREVIEW_HTTP_HEX" ;;
    esac
done
