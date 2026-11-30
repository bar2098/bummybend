#!/usr/bin/env bash
# Start bummybend inside the project's venv (creates it on first run).
set -e
cd "$(dirname "$0")"
if [ ! -x .venv/bin/python ]; then
  python3 -m venv .venv
fi
if [ -s requirements.txt ]; then
  .venv/bin/pip install -q --disable-pip-version-check -r requirements.txt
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
