import sys
from pathlib import Path

# The bridge is a folder of plain modules run as `python cli.py`; make them importable in tests.
sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
