from pathlib import Path
import sys

# This file must never run in a PHP-only build.
Path(sys.argv[1]).write_text("debugpy launched")
