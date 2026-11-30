# dmgbuild settings (https://dmgbuild.readthedocs.io). Needs no Finder session, so it works on CI.
#   dmgbuild -s scripts/dmg-settings.py -D app="Top Frame.app" -D background=dmg-bg.tiff -D volicon=icon.icns "Top Frame" out.dmg
import os

app = defines.get("app", "Top Frame.app")  # noqa: F821 (`defines` is injected by dmgbuild)
name = os.path.basename(app)

format = "UDZO"
files = [app]
symlinks = {"Applications": "/Applications"}
background = defines.get("background")  # noqa: F821
icon = defines.get("volicon")  # noqa: F821

window_rect = ((200, 140), (660, 400))
default_view = "icon-view"
icon_size = 128
text_size = 13
icon_locations = {name: (180, 200), "Applications": (480, 200)}
show_status_bar = False
show_tab_view = False
show_toolbar = False
show_pathbar = False
show_sidebar = False
arrange_by = None
