import sys

if "--selftest" in sys.argv:            # no windows: checks the GPU pipeline and ffmpeg, for CI
    from .selftest import main as selftest
    sys.exit(selftest())

from .app import main

main()
