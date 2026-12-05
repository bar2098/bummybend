#!/usr/bin/env bash
# Start bummybend inside the project's venv (creates it on first run).
set -e
cd "$(dirname "$0")"
# bummybend runs on Python 3.12 on every system (python-rtmidi, for MIDI, has no 3.13 builds yet).
# uv fetches a private Python 3.12 into its cache: nothing system-wide is installed or changed.
PY=3.12
UV="$(command -v uv || echo .tools/bin/uv)"
if [ ! -x "$UV" ]; then
  # any Python 3 can bootstrap uv; prefer a newer one (old pips can't install it)
  BOOT="$(command -v python3.13 || command -v python3.12 || command -v python3)"
  rm -rf .tools
  "$BOOT" -m venv .tools
  .tools/bin/python -m pip install -q --disable-pip-version-check --upgrade pip
  .tools/bin/python -m pip install -q --disable-pip-version-check uv
fi
if ! .venv/bin/python -c "import sys; sys.exit(sys.version_info[:2] != (3, 12))" 2>/dev/null; then
  rm -rf .venv
  "$UV" venv -q --python "$PY" .venv
fi
if [ -s requirements.txt ]; then
  "$UV" pip install -q --python .venv/bin/python -r requirements.txt
fi

# Hold the GPU at full clock while bummybend runs, back to normal on exit (see deck/README-gpu.txt).
GPU=/etc/bummybend/gpu-level
if [ -x "$GPU" ] && sudo -n "$GPU" high 2>/dev/null; then
  echo "GPU held at full clock while bummybend runs"
  trap 'sudo -n "$GPU" auto 2>/dev/null; echo "GPU back to normal power saving"' EXIT
  trap 'exit 130' INT TERM
fi

set +e
.venv/bin/python -m bummybend "$@"
