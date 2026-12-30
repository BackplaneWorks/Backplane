# dmgbuild writes Finder metadata without launching Finder or sending Apple Events.
import os

app = defines["app"]
files = [app]
symlinks = {"Applications": "/Applications"}
format = "UDZO"
filesystem = "HFS+"
icon = os.path.join(app, "Contents/Resources/Backplane.icns")
background = defines["background"]
window_rect = ((180, 140), (640, 360))
icon_size = 112
text_size = 14
icon_locations = {"Backplane.app": (160, 164), "Applications": (480, 164)}
