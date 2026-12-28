"""Generate the iPhone app icon: the clock from gen_icon.py with room around it.

iOS rounds the corners itself, so the icon is a full opaque square. The clock
fills about two thirds of it, in line with other home screen icons.

  py assets/gen_ios_icon.py
"""
import os
import re

from PIL import Image

HERE = os.path.dirname(os.path.abspath(__file__))
OUT = os.path.join(HERE, "../mobile/App/Assets.xcassets/AppIcon.appiconset/Clocked.png")
SIZE = 1024
CLOCK = 0.66  # clock diameter as a share of the icon

# Reuse the drawing code from gen_icon.py up to where it starts writing files.
source = open(os.path.join(HERE, "gen_icon.py"), encoding="utf-8").read()
drawing = re.split(r"^d\.ellipse\(\[CX - hub.*$", source, flags=re.M)
scope = {}
exec(drawing[0], scope)
scope["d"].ellipse([scope["CX"] - scope["hub"], scope["CY"] - scope["hub"],
                    scope["CX"] + scope["hub"], scope["CY"] + scope["hub"]], fill=scope["AMBER_HI"])

side = round(SIZE * CLOCK / (2 * scope["R"] / scope["S"]))
clock = scope["img"].resize((side, side), Image.LANCZOS)
icon = Image.new("RGBA", (SIZE, SIZE), scope["DARK"])
icon.alpha_composite(clock, ((SIZE - side) // 2, (SIZE - side) // 2))
icon.convert("RGB").save(OUT)
print(OUT, side)
