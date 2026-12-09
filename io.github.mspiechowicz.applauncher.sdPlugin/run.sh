#!/bin/sh
# OpenDeck may launch plugins from inside an AppImage/Flatpak env whose library and
# path overrides break host binaries (and the apps we start). Scrub them and hand
# over to a host Node >= 22 (native WebSocket). The user's own PATH is passed along
# so launched apps still find ~/.local/bin and friends. stdin -> /dev/null.
exec 0</dev/null
DIR="$(cd "$(dirname "$0")" && pwd)"

NODE="${APPLAUNCHER_NODE:-}"
if [ -z "$NODE" ]; then
  for c in /usr/bin/node /usr/local/bin/node "$HOME/.local/node/bin/node" "$HOME/.volta/bin/node"; do
    [ -x "$c" ] && NODE="$c" && break
  done
fi
[ -z "$NODE" ] && NODE="$(command -v node 2>/dev/null)"
if [ -z "$NODE" ]; then
  echo "applauncher: node not found (set APPLAUNCHER_NODE)" >&2
  exit 1
fi

exec env \
  -u LD_LIBRARY_PATH -u LD_PRELOAD \
  -u GIO_EXTRA_MODULES -u GSETTINGS_SCHEMA_DIR -u GDK_PIXBUF_MODULE_FILE \
  -u APPDIR -u APPIMAGE -u ARGV0 -u NODE_OPTIONS \
  -u QT_PLUGIN_PATH -u PYTHONHOME -u PYTHONPATH -u GTK_PATH \
  APPLAUNCHER_USER_PATH="$PATH" \
  PATH=/usr/bin:/bin:/usr/local/bin \
  "$NODE" "$DIR/plugin.js" "$@"
